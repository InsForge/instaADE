# How InstaADE works with each ADE

The README's [Supported ADEs](../README.md#supported-ades) says what you need and what to click. This page says what InstaADE does on the sandbox and on your computer for each ADE. To add an ADE, see [Adding an ADE](../DEVELOPMENT.md#adding-an-ade).

When an ADE's app is installed more than once, such as in both `/Applications` and `~/Applications`, InstaADE uses the real copy with the newest version. The version it shows is the copy it opens.

Some ADEs get an activity probe in `/usr/local/lib/instabox/activity.d`, which tells instabox when the ADE is busy, so the sandbox sleeps only when it is idle. The ADE's setup installs it. When an ADE's Open runs nothing else on the sandbox (Orca, Paseo), Open also installs or updates its probe in the background, once per sandbox and probe version while InstaADE runs. Open never waits for it, and a failure only goes to the log: the next Open tries again. It does not run while a setup of the same sandbox runs.

After Claude Code signs in on a sandbox, and in the background at each Open in cmux, Orca, Paradev, Herdr or Rex while it is signed in, InstaADE sets `hasCompletedOnboarding` in `~/.claude.json` there, so `claude` in a terminal does not ask to log in again.

When you delete a sandbox in InstaADE while an ADE's action runs on it (a new sandbox, **Open**, **Install**, **Reconnect**, **Terminal**, **Open in app.t3.codes**, **Open T3 server in browser**, **Pair a phone**, **Reinstall** or **No repo? Open a session**), such as Paseo's setup, that action shows no error: the delete cut it on purpose. An error that comes while the delete runs waits for it, and shows only when the delete fails and the sandbox stays. A sandbox deleted elsewhere, such as in the dashboard or on another computer, does not count: InstaADE cannot tell why the connection dropped, so the error shows. The line of a failed **Install**, **Reconnect** or new sandbox, with its **Retry**, goes once the list no longer has the sandbox.

## Picking an ADE

The menu at the top picks the ADE your sandboxes open in. InstaADE keeps the pick on this computer, for each instabox account.

- When an account has no pick on this computer, InstaADE asks where you code before it shows the list, such as right after the first sign-in. The ADEs on this computer come first. An ADE that is not here has **Get it**, which opens its download page and does not pick it. **No ADE**, picked at first, shows sandboxes only, with SSH.
- An account with no pick that has a sandbox with T3 (set up by Instabox 0.1.x) is not asked: InstaADE picks T3 Code for it. T3 Code on this computer alone picks nothing.
- When the app of the picked ADE is not on this computer, the list says so and offers its download. A pick of an ADE this computer does not run, such as cmux on Windows, shows No ADE.
- Picking another ADE drops the errors of the one you leave: the error line of its action (a new sandbox, **Open**, **Install**, **Reconnect**, **Terminal**, **Open in app.t3.codes**, **Open T3 server in browser**, **Pair a phone**, **Reinstall** or **No repo? Open a session**) when the error is about the ADE, such as its app, its setup, its CLI or its pairing (T3's [local proxy](#local-proxy), also when you deny it the keychain), and the line of an **Install**, **Reconnect** or new sandbox that failed in that ADE's setup, with its **Retry**. An error about your account or plan, the sandbox (a cooldown, a wake that timed out, the API) or the connection stays. Next steps of the ADE you leave hide until you pick it again ([Next steps](#next-steps)).
- A tip under the menu points at it once. It floats over the list, so nothing moves when it comes or goes, and it covers **New sandbox** until it ends, on purpose. **Got it**, or opening the menu, ends it on this computer.

## Next steps

For Orca, Paseo, Rex, OpenCode, a first Paradev setup that Paradev's CLI does not do, and Herdr Desktop without herdr-core, opening the ADE does not finish the job: you connect, add or set up the host in the ADE, or install herdr-core. Once Paradev's host runs, and Paradev's CLI is signed in, it has one step too, [Bring your repo to Paradev](#bring-your-repo): sign in to GitHub, then choose a repo. InstaADE then puts the next step on the sandbox, under its row and at the top of its details: numbered steps, **Copy** for the host name (Orca) or the address (Paseo, Rex, OpenCode), and **Done**.

- The step stays through other actions and screens, and when the popover hides. A pick of another ADE only hides it (below). It goes when you click **Done**, when the sandbox is deleted, and when you sign out or the account changes. InstaADE does not keep the step when it quits, but it keeps a **Done** on Orca's, Paseo's, Rex's or OpenCode's step (below).
- The step shows only while the [menu at the top](#picking-an-ade) picks its ADE, or the ADE that was picked when the step came. So when you pick another ADE, the steps of the ADE you leave hide. They are not done: pick their ADE again and they show as they are then, with the ticks InstaADE followed meanwhile, until **Done**. An **Open** or **Install** of another ADE than the pick, from the sandbox's details or the tray menu, brings its step to the pick you are in, also **No ADE**. The [GitHub sign-in](#github-sign-in) is for every ADE, so a pick does not hide it.
- While a new step of **Install**, **Reconnect** or a new sandbox waits, the popover stays open when the ADE takes the focus, on top of the ADE's window, so you can read the steps while you follow them. When you went on working in another window and the popover hid before the step came, the step shows it again, on top, without taking the focus from what you type in. A step that comes while the popover is on a screen without it, such as Settings, or for a sandbox of another workspace than the one shown, does neither, and a hold ends for good once its sandbox leaves the list, or once a pick hides the step, also when you pick its ADE again.
- **Escape** or the InstaADE icon hides the popover, and the step stays on the sandbox. While another app has the focus, click into the popover first, then press Escape. **Done**, going to a screen without the step, such as Settings, or a pick that hides the step lets the popover hide on blur again, unless an **Open** holds it.
- Every **Open** in an ADE, from the popover or the tray menu, keeps the popover open when the ADE takes the focus, with or without a step, and does not take the focus. It holds on every screen of the popover until you click the InstaADE icon or press **Escape**. An Open that fails holds nothing. A repo that Paradev's repo step clones holds the popover the same way ([Bring your repo](#bring-your-repo)).
- A popover held on top of another app takes your first click: a button there works at once, though the other app has the focus (the window's `acceptFirstMouse`).
- After **Done**, **Open in Orca**, **Open in Paseo**, **Open in Rex**, **Open in OpenCode**, **Open in Paradev** and **Open in Herdr** on that sandbox show the step no more. **Install** and **Reconnect** show it again. Orca, Paseo, Rex and OpenCode keep the host you added there, and connect to it by themselves, also after the sandbox slept. So InstaADE keeps their **Done** for your instabox account on this computer (`settings.json`), and an Open shows their step no more also after InstaADE quits. The saved **Done** goes when an **Install** or **Reconnect** shows the step again, until you click **Done** on it, and when the sandbox is deleted. For Paradev and Herdr, **Done** lasts until InstaADE quits. Paradev's set-up step goes by itself once its host runs, so its Install and Reconnect show it again only while the host is not set up.
- **Open** in the tray menu shows the popover when it leaves a step that shows in the pick, without taking the focus from the ADE.
- For Orca on macOS, InstaADE follows you through the steps: see [Following the steps in Orca](#following-the-steps-in-orca). Paseo, Rex, OpenCode and Paradev cannot be asked: Paseo's and OpenCode's steps wait for **Done**, and so does Rex's, unless Rex shows the sandbox's session with Remote Control on ([Going straight to the sandbox's session](#going-straight-to-the-sandboxs-session)). Paradev's set-up step goes once its host runs, and its repo step follows the GitHub sign-in and the clone that InstaADE runs, and waits for **Done**.
- The copy buttons copy text that holds no token. Paradev's SSH address holds one, so its step has no copy button: **Install Paradev** copies the address again.

## SSH tokens

InstaADE keeps two SSH tokens for each sandbox, in two keychain entries. Each token lasts 30 days. InstaADE uses the stored one while it has more than a day left, else it makes a new one.

- The **background token** is for an app that stays connected by itself and checks the connection every few seconds: cmux, Orca, Paseo, Herdr Desktop, Rex and OpenCode. When instabox applies background tokens to the sandbox, the connections of this token do not wake the sandbox and do not count as activity. So an idle app does not keep the sandbox awake. An agent at work still keeps it awake, through the ADE's activity probe and the sandbox's terminals and CPU. InstaADE asks for this token with `background: true`. An instabox that does not know background tokens makes an ordinary token. InstaADE then uses that token in its place, and writes this to its log once.
- The **ordinary token** is for a login that you start: the SSH command in the sandbox's details, **Open in Terminal**, Herdr, Amp, Paradev's host setup (its CLI and its SSH address) and the sign-in of Claude Code or Codex. Its connections wake the sandbox and count as activity.

The SSH host that Orca, Paseo, Herdr Desktop, Rex and OpenCode use holds the background token. An older InstaADE wrote that host with its one token, which is now the ordinary one. The host keeps its alias. Its `User` changes to the background token the next time InstaADE starts, or at the next **Open**. So you do not add the host again in Orca or Paseo.

## GitHub sign-in

So that git on a sandbox can clone and push your private repos, InstaADE signs GitHub's CLI (`gh`) in there, once for each sandbox, in every mode.

- InstaADE runs `gh auth status --hostname github.com` on a running sandbox once when its details open, and once when **Install**, **Reconnect** or a new sandbox ends. It never asks on a timer. A sandbox without `gh` gets no offer, and its details say "GitHub CLI is not installed".
- When `gh` is signed out, the sandbox shows **Sign in to GitHub** under its row and at the top of its details, after its ADE's next step. After **Install**, **Reconnect** or a new sandbox, it holds the popover open as a [next step](#next-steps) does. While Paradev's [repo step](#bring-your-repo) shows on the sandbox, this block does not: the repo step's first step offers the sign-in, shows its code and the wait, and names the account. When a pick of another ADE hides the repo step, this block shows in its place. **Done** or **Later** on the repo step also ends the green block that names the account, so it does not show after the repo step.
- **Later** hides it on that sandbox for good, also after a restart. InstaADE keeps this in `settings.json` in its config folder, for each instabox user, so another user of this computer still gets the offer. It drops the entry once the sandbox is gone. The **GitHub** row in the details always offers **Sign in**.
- **Sign in to GitHub** wakes the sandbox and runs `gh auth login --hostname github.com --git-protocol https --web` there, with no terminal and no browser on the sandbox. InstaADE copies the one-time code to your clipboard and opens `https://github.com/login/device` in your browser. Paste the code and click **Authorize**. Until the sign-in succeeds, fails, times out or is cancelled, the popover stays open on top of the browser, as it does for a [next step](#next-steps), and leaves the focus in the browser. **Escape** or the InstaADE icon hides it, and the sign-in goes on. **Open page again** opens the page again, and **Cancel** stops `gh`. It stops only the login InstaADE started (its process group), never a `gh auth login` you run on the sandbox yourself. The login keeps its files in `/tmp/instaade-gh.` and ten random letters and digits, and InstaADE removes only a folder of exactly that name that is yours and not a link. The code lasts 15 minutes. On Windows, InstaADE does not copy the code: click **Copy** in the block.
- Once `gh` is signed in, InstaADE runs `gh auth setup-git --hostname github.com`, so git uses `gh` for github.com. When `git config --global user.name` or `user.email` is empty, it sets your GitHub name (or your login) and your no-reply address, `<id>+<login>@users.noreply.github.com`. A value you set stays. The block turns green, with the account and who commits are by, until you click **Done**.
- The token stays on the sandbox, in `gh`'s own config. InstaADE never reads, logs, stores or sends it.

## T3 Code

InstaADE installs T3 at the same version as your T3 Code desktop app, then pairs them. On the sandbox it adds:

- T3 under `/opt/t3`, linked as `/usr/local/bin/t3`
- A `t3-instabox` service that runs the T3 server on port 3774, which InstaADE publishes for pairing
- An activity probe in `/usr/local/lib/instabox/activity.d/t3`, so the sandbox sleeps only when T3 is idle
- A preload, `~/.local/share/t3-instabox/forwarded-host.cjs`, that the service loads into `t3 serve` through `NODE_OPTIONS`. The instabox port proxy sends `Host: 127.0.0.1:3774` and the published address in `X-Forwarded-Host`. T3 checks DPoP proofs (T3 Code 0.1.12 and later) against a URL built from `Host`, so for a request that came through the proxy the preload puts the published address back in `Host`. It acts only when `Host` is `127.0.0.1:3774` and `X-Forwarded-Host` is `3774-<id>.<domain>`, where `<id>` is this sandbox's id from `/etc/instabox/identity` without its `m_` prefix (any id on a sandbox without that file). T3's own child processes do not load it.

Every **Open in T3 Code** pairs again. It wakes the sandbox, updates T3 to the app's version when it is behind and idle, and pairs them with a new code. The sandbox keeps the same address, so T3 Code updates the environment it saved, or adds it again when it lost it. On a sandbox marked with T3 that was never paired from this computer (set up from another computer, another build of InstaADE, or a copy that lost its list), Open first asks the sandbox for its T3 version. When T3 answers, Open pairs the same way, with no setup, and the sandbox counts as connected from here from then on. When T3 does not answer, or the sandbox cannot be asked, Open runs the same setup as **Install T3 Code**.

InstaADE never moves T3 on a sandbox back to an older version. When the sandbox runs a newer T3 than the app, InstaADE only pairs.

The setup writes `~/.local/share/t3-instabox/setup` with the id of the setup the running server was started with. A sync (Open, resume, a new T3 Code version) whose sandbox T3 is behind the app runs the whole setup at the app's version. One whose sandbox T3 is at or ahead of the app's version, but has an older id, keeps that version and brings only the probe, the preload and the unit up to date. Either way T3 restarts only while it is idle. When it is busy, nothing T3 uses changes and the next sync tries again.

An older setup refuses a DPoP pairing. T3 Code pairs with DPoP only when both the desktop app and the T3 on the sandbox are 0.1.11-nightly.20261118.4903 or later. Only then does a pairing wait for the setup. When the setup is older, **Open**, **Install** and the [browser and phone pairings](#t3-code-in-a-browser-or-on-a-phone) first bring it up to date. When T3 is busy or that fails, they do not pair, and show "T3 is busy on this sandbox. Try again when the agent is idle." or the error. When either side is older, the pairing uses a bearer token, which the older setup takes, and they pair as they always did. **Open** still syncs first, but a busy or failed refresh does not stop its pairing. The browser and phone pairings, and **Install** on a sandbox with a newer T3, run no refresh. **Install** on a sandbox whose T3 is not newer runs the whole setup as always, and stops when it fails.

T3 Code keeps a sandbox you delete in InstaADE, keeps trying to reach it, and shows that it "did not answer". T3 Code has no way for another app to remove it. So after you delete a sandbox that T3 Code on this computer paired with, InstaADE shows "T3 Code still lists <name>. In T3 Code, open Settings → Environments and remove it."

### T3 Code in a browser or on a phone

A sandbox T3 is on has three more actions, in its … menu and its details. Each shows whether or not T3 Code on this computer paired with the sandbox.

- **Open in app.t3.codes** opens T3 Code's web app, [app.t3.codes](https://app.t3.codes), in your default browser, at `https://app.t3.codes/pair?host=<published port>&label=<sandbox name>#token=<code>`. The web app lists every environment the browser paired with.
- **Open T3 server in browser** opens the T3 server on the sandbox itself, at `<published port>/pair#token=<code>`. Its own web UI shows that server only.
- **Pair a phone** shows a QR code to scan in T3 Code's mobile app, and the server URL and pairing code to type in instead. The QR code holds `<published port>/pair#token=<code>`, as `t3 pair` on the sandbox shows. **New code** makes another. The code stays in that dialog: it never enters the app's state.

Each one wakes the sandbox, brings an old setup up to date first when the T3 Code app on this computer needs that for a pairing, as **Open** does, and makes a new pairing code. A code works once, for 5 minutes. In a link, the code sits after the `#`, so the browser never sends it to a server.

- A browser and a phone reach the sandbox over HTTPS, so they pair with the published port, never with the local proxy. A sandbox with one of them connected stays awake.
- They leave T3 Code on this computer as it is: no change to its pairing, the proxy or the connected list. A sandbox you delete stays in the browser or the phone until you remove it there.

### Local proxy

T3 Code keeps a WebSocket open to the sandbox's published port, and instabox counts an open connection to a published port as use, so a sandbox with T3 Code open never sleeps. The local proxy fixes this. It is on by default for the T3 Code versions it was tried with. InstaADE started with `INSTAADE_T3_PROXY=0` in its environment runs no proxy and pairs as before.

- **Install** and **Open in T3 Code** pair T3 Code with a proxy on this computer, `http://localhost:<port>`, instead of the published port. Each sandbox keeps its own port, from 37800 up. A port given to a sandbox is never given to another, not even after the sandbox is deleted, since T3 Code keeps the deleted one's environment under that address and would refuse the new pairing there. Before they pair, they bring an older setup up to date as they do without the proxy (the proxy pairs with T3 there with DPoP, which needs it), with the same errors. The proxy is used only with the T3 Code versions it was tried with (0.1.13), and for a sandbox T3 Code already reaches through it, also after T3 Code updates itself (T3 Code would refuse the published port then). With `INSTAADE_T3_PROXY=any` it is used with every version.
- The proxy holds the connection to the sandbox while you use T3 Code. After 90 seconds with no action from you and no agent working, it closes the connection, and any stream it relays (such as a device view). The sandbox then pauses after its own auto sleep time.
- While the sandbox sleeps, the proxy answers T3 Code from what it recorded: the chat list, the chats it stored, settings and the like. Your next action, such as a message, wakes the sandbox, and T3 Code reconnects.
- The proxy wakes a sandbox the way instabox does for any use (SSH, a request to a public port): only a sandbox that paused itself for being idle. A sandbox you paused or stopped yourself, or that is pausing or stopping, stays offline. Your action in T3 Code then fails with "Sandbox offline" and what to do: resume or start it with `instabox resume` or `instabox start`, or use **Open in T3 Code**, which resumes or starts it as before. What T3 Code asks for on its own, or a refresh, fails with the same text when the proxy has no recorded answer, as soon as the proxy sees the pause (it reads the sandbox every 30 seconds), so nothing waits for the sandbox.
- The proxy talks to T3 on the sandbox with a DPoP session of its own: a key for each sandbox, paired with `t3 auth pairing create` and kept in the keychain with its token. The token lasts an hour and is renewed while you use T3 Code. When T3 refuses it and a new pairing fails too, T3 Code shows an error until you use **Open in T3 Code** again. A T3 older than 0.1.11 has no DPoP: the proxy uses a bearer session with it only with `INSTAADE_T3_PROXY=any`. When InstaADE starts again without `any`, the proxy of a sandbox paired that way does not start; its session stays in the keychain for a later start with `any`.
- T3 Code saves a sandbox under the id of its T3 server, and refuses a pairing link for an environment it saved under another address. So for a sandbox it already saved with its published port, **Open in T3 Code** shows a guide instead of the link: in T3 Code's Settings, under Environments, add the proxy as a route of that environment (**Routes**, **Add route**, then paste the pairing link the guide copies into **Host**), then remove the old route. The environment keeps its chats and settings. T3 Code tries every saved route each time it connects, so the old route must go. The guide shows for a sandbox InstaADE paired before whose proxy T3 Code never paired with. **Done** or **Don't show again** ends it for that sandbox, and so does T3 Code pairing with the proxy. The copied link works once, for 15 minutes, and leaves the clipboard a minute later. Copying works on macOS, Windows and Linux.

## cmux (macOS)

cmux connects over SSH by itself and uploads its own remote part, at the version of the cmux app, so InstaADE installs nothing and no versions must match. On the sandbox it runs one command, `mkdir -p ~/.local/state && chmod go-w ~/.local ~/.local/state`, because cmux refuses a group-writable state directory. **Open in cmux** wakes the sandbox first, since the SSH gateway refuses a paused one and the link does not wake it. Then it opens a `cmux://ssh` link with the sandbox's [background token](#ssh-tokens). When the sandbox does not wake, InstaADE shows the error and opens nothing.

The link holds the token, so InstaADE opens it only in the real cmux app in `/Applications` or `~/Applications`. Its bundle identifier must be `com.cmuxterm.app`, and `codesign` must find it signed with the Developer ID of Manaflow, Inc. (team `7WLXT3NR37`). InstaADE checks this when it looks for cmux, again before it wakes, creates or marks a sandbox for cmux, and again right before it makes or loads the token. It never opens the link in another handler of `cmux://` links or through cmux.com. Without that app, nothing opens and no token is made.

InstaADE opens the link with macOS's `open -a <cmux.app> -- <link>`, which returns once macOS has the link. It does not wait for cmux to start or for cmux's own **Open SSH Workspace in cmux?** dialog. At the first Open on a Mac, `open` can still report an error while macOS starts cmux with the link, and cmux then connects. So when cmux did not run before the Open and runs within 20 seconds after the error, the Open counts as done: no error shows, and the reason goes to the log. When cmux already ran, or does not start, the error shows, since nothing shows that the link reached cmux. The error and the log say what `open` printed, without the link or its token.

cmux has no idle probe yet, so the sandbox sleeps by its terminals and CPU.

## Orca

Orca connects over SSH by itself and installs its own server on the sandbox under `~/.orca-remote`, so no versions must match. InstaADE adds only an [activity probe](#orcas-activity-probe) there. Orca has no link that adds a host, but it imports the hosts in `~/.ssh/config`. So **Install Orca** and **Open in Orca** wake the sandbox, write it as a host to `~/.ssh/instabox/config` and start Orca. The sandbox then shows its [next step](#next-steps): open **Settings**, then **SSH Hosts** in Orca, connect the host and open `/data/home`. **Copy** in the step copies the host's alias. Orca reads `~/.ssh/config` when it starts, and else only when you click **Sync ~/.ssh/config** there (**Import** in older versions of Orca). So when Orca was already running, click **Sync ~/.ssh/config** first. A host you once removed in Orca does not come back with Sync: open the **...** menu next to **Add host** and choose **Restore removed hosts**.

```
# instabox-sandbox <sandbox id>
Host instabox-dev-1
  HostName ssh.instabox.sh
  Port 2222
  User <background token>
  StrictHostKeyChecking accept-new
  ForwardAgent no
  # instabox-account <instabox user id>
```

- The alias is `instabox-` and the sandbox name. When two sandboxes have the same name, the second one also gets the end of its id. A host keeps its alias, because Orca knows the host by it.
- `~/.ssh/config` gets one line at the top, `Include ~/.ssh/instabox/config`, so these options come before any `Host *`. InstaADE never changes another line there, and keeps a copy of the file in `~/.ssh/config.instabox.bak` before its first change. On Windows these files are in `%USERPROFILE%\.ssh`.
- `ForwardAgent no` is there because the InstaBox SSH gateway refuses agent forwarding, and Orca fails the whole connection when that request is refused.
- The hosts file holds the sandboxes' [background tokens](#ssh-tokens). On macOS and Linux only you can read it and its folder. When InstaADE gets a new background token for the sandbox, it rewrites `User`. A new ordinary token never changes the host.
- Tokens last 30 days. At startup, at sign-in and every few minutes, InstaADE renews the background token of each sandbox with a host once it has fewer than 7 days left, or when it has none yet. That is an API call only and never wakes the sandbox. When the host cannot take the new token, the stored token stays behind, so the next pass tries again.
- Deleting the sandbox in InstaADE removes its host. A full refresh removes the host of any sandbox no longer in your sandbox list, and signing out removes your hosts. InstaADE changes only the blocks it marked. Orca keeps a host it imported until you remove it in Orca.
- The hosts file is shared by every instabox account that signs in on this computer, in InstaADE and in InstaADE Preview. So each block ends with the account that wrote it (`# instabox-account`, an indented comment, which ssh skips), and an account renews and removes only its own blocks. A new background token, such as the one **Open in cmux** makes, goes only into a block of the account whose token it is. Only an **Open** of Orca, Paseo or Herdr Desktop writes a block for the signed-in account, also over another account's block of a sandbox the two share, which then names the signed-in account. Signing in with another account, or another account's full refresh, leaves your blocks as they are, until you sign in again. Their tokens may run out meanwhile: your next sign-in renews them.
- A block an older InstaADE wrote names no account. It becomes yours at a full refresh whose sandbox list has its sandbox. Until then it is renewed and removed by no one, also when your list lacks its sandbox: it may be another account's. Signing out removes it when your list has its sandbox. An older InstaADE still reads every block, since the account is one more indented line of it.
- On macOS, InstaADE starts only the real Orca app in `/Applications` or `~/Applications`. Its bundle identifier must be `com.stablyai.orca`, and `codesign` must find it signed with the Developer ID of team `6CX3WHS9HZ`. InstaADE checks this when it looks for Orca, again before it wakes, creates or marks a sandbox for Orca, and again after the wake, right before it makes or loads the token.
- On Windows, InstaADE starts `Orca.exe` where the installer puts it (`%LOCALAPPDATA%\Programs\Orca` or `%ProgramFiles%\Orca`). It starts it only when the file's version resource names the product Orca and holds a version, read from the file each time. There is no signature check on Windows yet.

### Following the steps in Orca

While Orca's next step shows, InstaADE asks Orca what it knows of the host: `orca host list --json`, with the CLI inside the Orca app (`Orca.app/Contents/Resources/bin/orca`), in a bare environment. The call only reads, stays on your computer and never reaches the sandbox, so it does not keep the sandbox awake. **Install** and **Open** never wait for it.

- Each watch first checks the Orca app again, as before a token, and asks only the app that passed. It asks every 3 seconds while the popover shows, and not while it is hidden, since nobody sees the ticks then. When the same step shows again, such as after **Open in Orca**, its ticks stay until Orca answers.
- A pulsing dot marks the step you are on. Once Orca lists the host, steps 1 and 2 get a tick. Once Orca has an SSH connection to it, step 3 gets one, and InstaADE also asks `orca project setups --json`, only then: once Orca has a project on that host with `setupState` `ready`, at any path, step 4 gets a tick, the block turns green and InstaADE asks no more (an error there leaves step 4 waiting). The block stays until you click **Done**.
- InstaADE decides by what the call does, never by Orca's version. When the app has no CLI, the call fails or takes more than 5 seconds, Orca does not know the command, or the host's own row has no `connected`, true or false, the step shows plain numbered steps and InstaADE asks no more. Rows of other hosts do not count. An Orca that does not answer yet, because it starts or you quit it, is asked again for a minute. On Windows, InstaADE does not ask Orca yet.
- A watch ends after 10 minutes of the popover showing, and when the step goes or the account changes. Each time the step shows again, a new watch follows it, so a step that turned plain is followed again: **Open in Orca** shows it again until you click **Done**, and **Reconnect** always does.
- Orca's CLI cannot add or connect an SSH host, or add a project on one: Orca's app owns its SSH connections. So InstaADE cannot do these steps for you.

### Orca's activity probe

**Install Orca** and **Reconnect** add an activity probe in `/usr/local/lib/instabox/activity.d/orca`, so the sandbox does not sleep while an Orca agent works. Orca's server on the sandbox keeps running its agents after you quit Orca. An agent in a chat runs with no terminal, so without the probe the sandbox could pause under it. The probe asks Orca's server with Orca's own command, `orca agent list --json`, which the server puts in `~/.orca/cli/bin`. The answer takes about 0.2 seconds.

That server, `orcad`, is what Orca 1.4.225 and later run on an SSH host. Orca 1.4.224 and older run a relay there instead, `~/.orca-remote/relay-<version>/relay.js`, which keeps its terminals after you quit Orca. The relay has no agent list on the sandbox: its own command asks the Orca app on your computer. So with a relay and no `orcad`, the probe says idle and names the relay, and whether the app is connected. The agents of such an Orca run in the relay's terminals, which the sandbox's terminal check counts.

- An agent that is `working`, or in a state the probe does not know, keeps the sandbox awake.
- Agents that are `waiting` or `blocked` on you, or `done`, let it sleep. So does a sandbox where Orca's server does not run. Then the probe does not call the server.
- When the server does not answer within 4 seconds, or is too old for `agent list`, the sandbox sleeps by its terminals and CPU, as without the probe.
- Each call counts as use of Orca's server. So while the sandbox runs, the server does not stop after its 15 idle minutes. It uses no CPU while idle, and it sleeps with the sandbox.
- When the probe cannot be written, such as on a sandbox without `sudo`, Orca still installs, without the probe.
- **Open in Orca** installs or updates the probe in the background, so a sandbox that got Orca before the probe existed gets it at its next Open.

## Paradev (macOS)

Paradev (formerly Superset) runs a sandbox as one of its hosts, and sets the host up by itself over SSH: its CLI installs itself and a `superset-host` user service on the sandbox, which then connects out to Paradev's relay. InstaADE has Paradev's own CLI do this when the CLI is signed in. Else it hands the setup to you in Paradev. Either way InstaADE adds only an idle probe, once the host runs.

**Install Paradev**, a new sandbox in Paradev mode, and **Reconnect** wake the sandbox and check with one command on it that `superset-host` is active. When it is, the sandbox gets the idle probe and `paradev` in its mark, and it [opens in Paradev](#open-in-paradev), with **Bring your repo to Paradev** when the CLI can. When it is not, Paradev's CLI sets the host up.

### Paradev's CLI sets the host up

InstaADE runs the CLI in the Paradev app it checked, `Contents/Resources/resources/bin/superset`, with only `HOME` and a short `PATH` in its environment:

1. `superset hosts add --help` must succeed, so the CLI has the command (Paradev 2.0.12 has it). `superset auth whoami --json` must succeed, so the CLI is signed in. Both only read.
2. InstaADE logs in to the sandbox once with `/usr/bin/ssh` and the [ordinary token](#ssh-tokens), and runs `true`. The first time, ssh adds the gateway's host key to `~/.ssh/known_hosts` without asking, as for **Open in Terminal**. The CLI's own login has no terminal to ask about a new key.
3. `superset hosts add ssh://<SSH token>@<gateway>:<port> --yes --name <sandbox name>` installs the CLI on the sandbox, signs it in to the CLI's organization with an API key named for the host, starts `superset-host`, and waits until the host is online. The progress says **Installing Paradev**. InstaADE stops the CLI after 5 minutes.
4. InstaADE checks `superset-host` again with the same command. When it is active, the sandbox gets the probe and `paradev` in its mark, and it [opens in Paradev](#open-in-paradev).

After the CLI, whatever it said, InstaADE checks the Paradev app again before it copies the address or opens anything, since even the two checks can take seconds. When the CLI is missing, has no `hosts add`, or is not signed in, InstaADE says nothing and you set the host up in Paradev, below. When the CLI fails or runs past 5 minutes, or the host still does not run after it, you get the same steps, and the error line says why. The reason never holds the address or the token.

InstaADE never starts `superset auth login`. It opens a browser, can ask you to paste a code, and asks which organization to use when you have several, and InstaADE has no terminal to show that in. It would also leave the CLI signed in for every later use. To have **Install Paradev** set the host up for you, sign the CLI in once: run `paradev auth login` in a Paradev terminal.

### Set up the host in Paradev

When the CLI does not set the host up:

1. **Install Paradev** copies the sandbox's SSH address, `ssh://<SSH token>@<gateway>:<port>`, and opens Paradev's host settings. A minute later InstaADE clears the address from the clipboard, unless you copied something else since. When InstaADE quits before then, it clears the address on the way out by the same rule. The sandbox shows steps 2 and 3 as its [next step](#next-steps). Click **Install Paradev** again to copy the address again.
2. In Paradev, click **Set up a host over SSH** and paste the address.
3. Click **Install Paradev** again. InstaADE checks with one command on the sandbox that `superset-host` is active. Only then does the sandbox get the idle probe and `paradev` in its mark, it opens in Paradev, and its next step goes.

### Open in Paradev

**Open in Paradev** wakes the sandbox, since Paradev does not wake a sleeping one, and reads its machine id. The host id is the one Paradev derives from that machine id. It opens Paradev's new-workspace page with the host picked, `superset://new-workspace?host=<host id>`, and shows [Bring your repo to Paradev](#bring-your-repo) on the sandbox. A new host has no project, and that page asks for one, so the step brings your repo first. **Open in Paradev** never makes or opens [the sandbox's session](#the-sandboxs-session): **No repo? Open a session** on the step does. **Reconnect** checks the host again.

- The step needs Paradev's CLI, which clones the repo and makes the session. So before it shows, InstaADE checks the CLI in the app it checked, in the same bare environment as above: `superset projects create --help` must name `--clone`, `--import` and `--parent-dir`, and `superset auth whoami --json` must succeed. Both only read and reach no host. Then it checks the Paradev app again before the page opens.
- When the CLI is missing, has no such projects, or is not signed in, the page opens with nothing more, as before the step, and the reason goes to the log. The [GitHub sign-in](#github-sign-in) block offers the sign-in on its own then. To get the step, sign the CLI in (`paradev auth login` in a Paradev terminal), then click **Open in Paradev** again.
- After **Done** or **Later** on the step, **Open in Paradev** opens the page with nothing more until InstaADE quits, and asks the CLI nothing. **Install** and **Reconnect** show the step again.
- A host that has a project of your repo already: choose the repo on the step, and InstaADE opens that project without a clone. Paradev's own page lists the host's projects too.

### The sandbox's session

A session is a folder Paradev makes on the host, with its own git repo, where you can prompt without a project. **No repo? Open a session** on the step finds or makes the sandbox's session, with the CLI as above (signed in, in a bare environment):

1. `superset workspaces list --host <host id> --json` lists the host's workspaces. It only reads, and is asked again for up to 30 seconds while a host that just woke reconnects. The sandbox's session is the newest one named after the sandbox whose `archivedAt` is there and null. A session of that name without the field opens nothing and makes nothing, and the error line says the CLI's answer is in a form InstaADE does not know.
2. Without one, `superset workspaces create --host <host id> --session --name <sandbox name> --json` makes it.
3. InstaADE checks the Paradev app again, since the CLI can take a minute or more. It opens `superset://v2-workspace/<id>`, the form the CLI makes, built only from the session's id when that id is a UUID in lowercase hex (the row's own `url` is never opened). It opens it by its path, only in the same app whose CLI found or made the session, at a version it read before and after the CLI and found equal. When another copy or version of Paradev is the one to use now, nothing opens, and the error asks you to click **No repo? Open a session** again, which finds the session at once. When a version cannot be read, nothing opens either, with the error of an app that fails its check. `superset workspaces open` would hand the link to whichever app macOS picks for `superset://`.

- Making a session commits once, so it fails when git on the sandbox has no name or email, as on a new sandbox. Then nothing opens, and the error names only what the step offers: **Sign in to GitHub**, which sets them; or, when GitHub is signed in there, or the sandbox has no GitHub CLI and the step has no sign-in, setting `user.name` and `user.email` there yourself.
- Any other failure opens nothing, and the error line says why.
- `superset://new-workspace?host=<id>&session=true` does not pick **No project**: Paradev passes a link's search values as text, and the page checks for `true`.

The address holds an SSH token, so InstaADE copies it, gives it to Paradev's CLI, and opens Paradev's links only for the real Paradev app in `/Applications` or `~/Applications`, named `Paradev.app` or, before the rename, `Superset.app`. Its bundle identifier must be `com.superset.desktop` (the Canary build is not supported), and `codesign` must find it signed with Paradev's Developer ID (team `2HVBK29S3C`). InstaADE checks this when it looks for Paradev, again before it wakes, creates or marks a sandbox for Paradev, again right before it makes or loads the token or opens a link, and again after the CLI ran. The CLI runs only from the app that passed the check, whose signature covers the CLI's file. The address goes to the CLI on its command line, as the token does for **Open in Terminal**. Of what the CLI prints, the log and the error line get only the reason of a failure, without the address or the token. It never opens a `superset://` link in another handler. A Mac can have both `Paradev.app` and `Superset.app`, with the same identifier. InstaADE then uses the newest, and opens the links in it by its path, never in the copy macOS would pick.

### Bring your repo

Paradev's own **Add project** → **Clone from URL** clones onto your Mac, never onto the sandbox. So the step **Bring your repo to Paradev** has InstaADE clone the repo on the sandbox, with Paradev's CLI. It is the one Paradev block on the sandbox: the [GitHub sign-in](#github-sign-in) block does not show next to it.

1. **Sign in to GitHub** on this sandbox. The button starts the [GitHub sign-in](#github-sign-in), which also gives git there a name and email. While it waits, this step shows the code, **Copy**, **Cancel** and **Open page again**, as the GitHub block does. Once GitHub is signed in there, the step names the account and moves on to **Choose a repo** by itself. A sandbox without the GitHub CLI skips this step.
2. **Choose a repo** opens a list of your repos. InstaADE wakes the sandbox and runs this there once: `gh api 'user/repos?sort=updated&per_page=100&affiliation=owner,collaborator,organization_member'`. It keeps only each repo's name, whether it is private or a fork, and when it changed. So the list has the 100 repos that changed last, of your own, those you work on and those of your organizations. The search box filters them.
3. To pick a repo that is not in the list, paste `https://github.com/<owner>/<repo>` in the search box, with or without `.git` or a `/` at the end, or type `<owner>/<repo>`. InstaADE takes no other address: no other host, no `git@` or `ssh://`, no `ext::` or `file://`. The owner and the repo name must be in GitHub's own form, since they go into a git URL and a folder on the sandbox. Any other text with a `/`, `:`, `@` or `\`, one that starts with `github.com`, or one that ends with `.git` shows in red with the two forms that work, and nothing clones. A word without these, such as `insta`, only searches the list.
4. A click on a repo starts at once. Paradev's CLI runs from the app InstaADE checked, with the same bare environment as above:
   1. `superset projects list --host <host id> --json`. When the host has a project of that repo, InstaADE opens it. Nothing clones.
   2. Else InstaADE looks at `/data/home/<repo>` on the sandbox with one command. When nothing is there, `superset projects create --host <host id> --clone https://github.com/<owner>/<repo>.git --parent-dir /data/home --name <repo> --json` clones it. When the folder is a git repo of its own whose `origin` is that repo, `superset projects create --host <host id> --import /data/home/<repo> --name <repo> --json` makes it a project. Anything else in the folder gives an error that names the folder, and nothing clones.
   3. InstaADE checks the Paradev app again, then opens `superset://new-workspace?host=<host id>&projectId=<project id>`. As for the session's link, it opens it by its path, only in the same app whose CLI gave the project id, at a version read before and after the CLI and found equal. It takes the project id only as a UUID in lowercase hex.

- While the CLI works, the step shows the repo, a bar and **Cancel**. The CLI gives no percentage, so the bar only shows that it works. InstaADE stops the CLI after 10 minutes.
- From the click on, the clone holds the popover as an **Open** does, so it stays when Paradev takes the focus. A clone that fails or is cancelled holds nothing.
- **Cancel** stops the CLI at once. Paradev's host on the sandbox may still finish a clone that the CLI started. When you choose that repo again, InstaADE finds its project.
- Once Paradev opens the repo, the step turns green, until you click **Done**. **Choose another repo** opens the list again.
- An error shows in red, in the step or in the list, and you choose again from there: GitHub not signed in, a list that failed, a CLI that failed or ran past its time, or a Paradev app that changed while the CLI ran.
- **Later** and **Done** take the step off as **Done** does on any [next step](#next-steps): **Open in Paradev** shows it no more until InstaADE quits, and **Install** and **Reconnect** show it again.
- **No repo? Open a session**, under the step's buttons, is for prompting without a repo, and is the only way InstaADE opens [the sandbox's session](#the-sandboxs-session). It holds the popover as an **Open** does. The step stays.
- GitHub's token stays on the sandbox, in `gh`'s own config. The list carries only the four fields above.

### The Paradev probe

Paradev's host reaches Paradev through its relay, which the sandbox's idle check does not count, and Paradev's chat agents run without a terminal. So, by its terminals and CPU alone, the sandbox could sleep under a working agent. When `superset-host` is active, the command that checks the host also installs an activity probe in `/usr/local/lib/instabox/activity.d/paradev`, or brings it up to date. **Install Paradev**, **Reconnect** and **Open in Paradev** all run that command, so a sandbox set up before the probe existed gets it at its next **Open in Paradev**. When the probe cannot be installed, the check still answers as before.

The probe reads the host's address and token from `~/.paradev/host/<org>/manifest.json`, which the host writes at every start (`~/.superset` before the rename), and asks the host for its agents. It sends the token only to an address on the sandbox, follows no redirect, and never prints it.

- An agent keeps the sandbox awake while its last event is `Start` (a turn in progress) or `Attached` (an agent that is starting), or an event the probe does not know.
- An agent that waits for you (`PermissionRequest`), is done (`Stop`) or failed (`Failed`) does not, unless one of its subagents still runs (a subagent can run in the background after its agent's turn ends). Paradev drops a subagent it has not heard from in 10 minutes.
- A terminal agent counts for at most 30 minutes after its last hook, or the last hook of one of its running subagents. Claude Code fires no hook when you interrupt it, so its last event stays `Start`. A working agent fires a hook after every tool call.
- A chat agent counts for at most 6 hours after its turn started, since Paradev records a chat agent's state only when it changes.
- An agent still `Attached` after 5 minutes waits for its first prompt, and does not count. An agent whose event has no time counts only by the hooks of its running subagents.
- Without a host, or when the host does not run, the probe says idle.
- When the probe fails, for example when the host turns its token down or answers in a form the probe does not know, it exits with an error. The sandbox server counts that as idle.

## Paseo

Paseo runs a daemon on every machine it works on, and its desktop app connects to that daemon. Over SSH, the app runs `ssh -W 127.0.0.1:6767 <host>` with your OpenSSH config, and it installs and starts nothing on the host. Paseo has no link that adds a host. So InstaADE runs the daemon on the sandbox and writes its host, and you add the host in Paseo once:

1. **Install Paseo** wakes the sandbox. When the sandbox has no `paseo`, InstaADE installs the Paseo CLI at your app's version, with `npm install -g @getpaseo/cli@<version>`. The standard sandbox has Node.js and npm, and its global npm folder needs no sudo.
2. It runs the daemon as the `paseo-instabox` service. The service runs `paseo daemon run` in a login shell, so the daemon finds Claude Code, Codex and the other agent CLIs on your PATH. The daemon listens on `127.0.0.1:6767` only, starts at boot and restarts when it fails. Once it answers, the sandbox gets `paseo` in its mark.
3. InstaADE writes the sandbox as a host in `~/.ssh/instabox/config`, the same host as for [Orca](#orca), with the same `Include` line, token renewal and cleanup. Then it copies `ssh://instabox-<name>` and starts Paseo. The address holds no token: ssh reads the login from the host.
4. In Paseo, open **Settings**, click **Hosts**, then **Add host** and **Remote SSH**. Paste the address as the **SSH host** and click **Connect**. Paseo 0.17.5 and older have no **Hosts** there: click the host under **Host** in Settings, which opens **Switch host**, then **Add host**. Paseo keeps the host. The sandbox shows this as its [next step](#next-steps), whose **Copy** copies the address. The first time Paseo starts, it shows its setup (**Welcome to Paseo**) before its window, with its own **Skip setup**, so the next step does not mention it.

**Open in Paseo** wakes the sandbox, writes the host, copies the address and starts Paseo. On the sandbox it only brings the probe up to date, in the background. **Reconnect** runs the setup again, which starts a stopped daemon and brings the probe up to date.

InstaADE never updates or restarts a Paseo the sandbox already has: the daemon may be running agents, and Paseo's app and daemon work across versions. To update it, run `npm install -g @getpaseo/cli` on the sandbox, then `sudo systemctl restart paseo-instabox`.

On Windows, InstaADE does not copy the address when it starts Paseo. Click **Copy** in the sandbox's next step.

Paseo reads the host, which holds an SSH token, so InstaADE starts only the real Paseo app:

- On macOS, Paseo in `/Applications` or `~/Applications`. Its bundle identifier must be `sh.paseo.desktop`, and `codesign` must find it signed with Paseo's Developer ID (team `99ZMJMKU9Y`). InstaADE checks this when it looks for Paseo, again before it wakes, creates or marks a sandbox for Paseo, and again after the wake, right before it makes or loads the token.
- On Windows, `Paseo.exe` where the installer puts it (`%LOCALAPPDATA%\Programs\Paseo` or `%ProgramFiles%\Paseo`). InstaADE starts it only when the file's version resource names the product Paseo and holds a version, read from the file each time. Paseo's Windows app is not signed, so there is no signature to check.

### The Paseo probe

Paseo's daemon runs its agents without a terminal. Once you quit Paseo, the sandbox's terminals and CPU can look idle under a working agent, so the sandbox could sleep under it. The setup, which **Install Paseo** and **Reconnect** run, also installs an activity probe in `/usr/local/lib/instabox/activity.d/paseo`, or brings it up to date. **Open in Paseo** installs or updates the probe and the CLI link (below) in the background, so a sandbox set up before the probe existed gets it at its next Open.

The probe asks the daemon on `127.0.0.1:6767` with the Paseo CLI: `paseo ls` for the agents, and `paseo permit ls` for the permissions and questions that wait for you. It runs with a short PATH, so the setup links the CLI as `~/.local/share/paseo-instabox/paseo`.

- An agent keeps the sandbox awake while it runs or starts, or has a status the probe does not know.
- An agent that waits for your permission or answer does not, so a question you forgot does not keep the sandbox awake.
- Without a daemon, or with no agent at work, the probe says idle.

## Herdr

Herdr is a terminal workspace manager for coding agents. It runs on the sandbox, and InstaADE opens it in your terminal over SSH. Nothing of Herdr runs on your computer, and no app gets an SSH token. When [Herdr Desktop](#herdr-desktop), Herdr's own app, is on your Mac, **Open in Herdr** opens the sandbox there instead, and the terminal stays one click away.

**Install Herdr** wakes the sandbox and runs one command on it:

- When an SSH command cannot find `herdr`, the command runs Herdr's install script, `https://herdr.dev/install.sh`. It puts the latest Herdr in `~/.local/bin/herdr` and checks its SHA-256. An SSH command's PATH has no `~/.local/bin`, so InstaADE links Herdr as `/usr/local/bin/herdr`. A Herdr the sandbox already has stays as it is.
- Then it prints `herdr --version`. When the command fails or prints no version, the sandbox does not get `herdr` in its mark.

Then Herdr opens, as with **Open in Herdr**. **Reconnect** runs the same command again, which installs nothing while Herdr is there, and opens Herdr.

**Open in Herdr** wakes the sandbox, since the SSH gateway refuses a paused one. Then it opens your terminal with this command:

```
<OpenSSH client> -t -o StrictHostKeyChecking=accept-new -p 2222 <SSH token>@ssh.instabox.sh herdr
```

- The OpenSSH client is the one InstaADE found, by its full path, such as `/usr/bin/ssh` or `C:\Windows\System32\OpenSSH\ssh.exe`. InstaADE looks for it again right before it makes or loads the token, and the one it finds then is the one that runs.
- InstaADE builds the command from the host, port and token the API answers, not from the SSH command it shows. When the host or the token holds anything but letters, digits, `.`, `_` and `-`, or starts with `-`, nothing opens. **Open in Terminal** builds and checks its login the same way, and runs `ssh`.
- On macOS the terminal is Terminal, as for **Open in Terminal**: the command goes into a temporary `.command` file that only you can read, and InstaADE removes it 10 seconds later. On Windows it is Windows Terminal, else a console window.
- The token is the [ordinary token](#ssh-tokens), the one the SSH command in the sandbox's details uses: the stored one while it has more than a day left, else a new 30-day one. It goes on the command line, never through the SSH host of Orca and Paseo.
- The first time, ssh adds the gateway's host key to `~/.ssh/known_hosts` without asking.
- Herdr keeps its panes in a server on the sandbox. Closing the terminal, or detaching with `ctrl+b q`, leaves the agents running, and the next Open attaches to them again. `herdr server stop` on the sandbox ends them.

InstaADE never updates Herdr on the sandbox. Run `herdr update` there to update it.

On your computer, InstaADE needs only the OpenSSH client: `/usr/bin/ssh` on macOS, and on Windows `ssh.exe` on the PATH, else in `System32\OpenSSH`. Settings shows its version next to Herdr. Without it, nothing wakes or changes, and InstaADE asks you to install the OpenSSH client.

Herdr has no idle probe yet, so the sandbox sleeps by its terminals and CPU.

### Herdr Desktop

Herdr Desktop runs its terminals in herdr-core (`hc`), a background program on your Mac that reaches other machines over SSH and runs its own herdr-core there. When Herdr Desktop is on your Mac and passes its check, **Open in Herdr**, **Install Herdr**, **Reconnect** and a new sandbox in Herdr mode open the sandbox there instead of in a terminal. Each of them looks for Herdr Desktop and checks it before it touches the sandbox. When Herdr Desktop is here and fails its check, the flow stops there with the error: nothing wakes, is created, set up or marked. When it is not here, the flow ends in the terminal, also if Herdr Desktop turns up meanwhile. When it passes:

1. InstaADE wakes the sandbox. Herdr Desktop's connection does not wake a paused one.
2. It writes the sandbox as a host in `~/.ssh/instabox/config`, the same host as for [Orca](#orca), with the same `Include` line, token renewal and cleanup. The host holds the sandbox's [background token](#ssh-tokens): herdr-core stays connected by itself, so its connection does not keep the sandbox awake.
3. It runs `hc machine ls --json`. When herdr-core has a machine whose target is the host's alias, such as one you added with Herdr Desktop's **Add machine**, InstaADE uses it. Else `hc machine add instabox-<name> --name=<sandbox name> --install --json` adds the host. herdr-core reaches the sandbox through it and copies herdr-core there when it has none. When the name is taken, InstaADE adds the host once more without a name, and herdr-core names the machine after the alias. InstaADE stops it after 5 minutes.
4. It starts Herdr Desktop and shows the sandbox's space. `herdr-app ls` lists the spaces, and the first one on the machine is shown with `herdr-app do space.select`. Without one, `herdr-app do space.new` makes one in the sandbox's home, named after the sandbox. Herdr Desktop shows a machine's spaces only while herdr-core is connected to it, and answers only once its window is up. So InstaADE waits until `hc machine ls --json` says `connected` and the window answers, and tries every second for up to a minute.

Neither CLI gets the token: ssh reads it from the host. Both run with only `HOME` and a short `PATH`, no input and a time limit. Of what they print, the error gets only the reason of a failure, without the token. **Install Herdr** still installs `herdr` on the sandbox, so the terminal works too.

InstaADE uses only the real apps:

- Herdr Desktop is `Herdr.app` in `/Applications` or `~/Applications`. Its bundle identifier must be `dev.herdr.app`, and `codesign` must find it signed with the Developer ID of Herdr, Inc. (team `2W9652Q7QR`). InstaADE checks it before the flow touches the sandbox, again before the token, and again after herdr-core ran, before it starts anything. `herdr-app` is the app's own executable, `Herdr.app/Contents/MacOS/Herdr`. Its calls that show the space run from the app checked last, with no new check before each call.
- herdr-core is the file `~/.local/bin/herdr-core` leads to, where Herdr Desktop and Herdr's installer put it. It must be signed as `dev.herdr.core` by the same team. InstaADE runs that file by its own path. It checks it at the start of each of the two steps that use it: before it adds the sandbox as a machine, and before it shows the sandbox's space. It does not check it again before each call within a step (up to four calls to add the machine, and a call every second for up to a minute to show the space). So a herdr-core replaced in the seconds between those calls would run unchecked.

What you may still do in Herdr Desktop:

- Without herdr-core, InstaADE starts Herdr Desktop, which offers to install it, and the sandbox shows a [next step](#next-steps): install herdr-core when Herdr Desktop asks, then click **Open in Herdr** again.
- The first time Herdr Desktop starts, it shows its own welcome (**Welcome to Herdr**) over the window. Close it or click through it.

When Herdr Desktop or herdr-core fails its check, or a CLI fails or runs past its time, nothing opens in a terminal by itself. The error says why, in red. **Terminal** next to **Open** in the sandbox's details opens Herdr in your terminal, with the ordinary token, as without Herdr Desktop. It keeps the popover open as **Open** does. It shows while Herdr Desktop is here, also when Herdr Desktop fails its check: the sandbox's details then say it could not be verified, and Settings adds "not verified" after its version. InstaADE looks for Herdr Desktop at launch, every few minutes, at **Check again**, and at each **Open in Herdr**, so the button follows what the last Open found. When Herdr Desktop is gone during an Open, the error says to click **Open in Herdr** again, which then uses the terminal.

Herdr Desktop's terminals run in herdr-core on the sandbox, not in the `herdr` that **Install Herdr** puts there. So a space in Herdr Desktop and Herdr's panes in the terminal are separate, each with its own agents, in the same files on the sandbox.

When the sandbox pauses, Herdr Desktop shows its machine as unreachable, and **Open in Herdr** wakes it again. Herdr Desktop keeps the machine when you delete the sandbox in InstaADE: remove it in Herdr Desktop, or with `hc machine rm <name>`.

Herdr Desktop ships for Macs with Apple silicon, Linux and Windows. InstaADE uses it on macOS only: herdr-core's own installer runs on Linux and macOS, and where the Windows app keeps its core was not checked. On Windows, Herdr opens in the terminal.

## Amp

Amp is a coding agent whose CLI runs in a terminal. Like Herdr, it runs on the sandbox, and InstaADE opens it in your terminal over SSH. Nothing of Amp runs on your computer, and no app gets an SSH token.

**Install Amp** wakes the sandbox and runs one command on it:

- When an SSH command cannot find `amp`, the command runs Amp's install script, `https://ampcode.com/install.sh`. It puts the latest Amp in `~/.amp/bin/amp`, checks its SHA-256 and links it as `~/.local/bin/amp`. Amp is one binary and needs no Node.js. InstaADE runs the script with `~/.local/bin` on its PATH, so the script changes no shell profile. An SSH command's PATH has neither folder, so InstaADE links Amp as `/usr/local/bin/amp`. An Amp the sandbox already has stays as it is.
- The download stops after 60 seconds and the install script after 5 minutes. When the download fails, the error ends with "Could not download Amp's install script." When the script fails or runs out of time, the error shows its last 3 lines and one line that says which.
- Then it prints `amp --version`. When the command fails or prints no version, the sandbox does not get `amp` in its mark.

Then Amp opens, as with **Open in Amp**. **Reconnect** runs the same command again, which installs nothing while Amp is there, and opens Amp.

**Open in Amp** opens your terminal as **Open in Herdr** does, with the same checks and the same [ordinary token](#ssh-tokens). The SSH session runs `amp`:

```
<OpenSSH client> -t -o StrictHostKeyChecking=accept-new -p 2222 <SSH token>@ssh.instabox.sh amp
```

The first time, Amp is not signed in on the sandbox, and it asks `Would you like to log in to Amp? [(y)es, (n)o]`. When you press `n`, Amp stops and the terminal session ends. **Open in Amp** asks again. To sign in:

1. Press `y`. Amp shows a link, `https://ampcode.com/auth/cli/device?user_code=…`, and a code, then waits. The sandbox needs no browser.
2. Open the link in a browser on your computer. When that browser is not signed in to ampcode.com, the link opens Amp's full sign-in page (email, Google and other ways), not a page with only a button to approve. Sign in there.
3. Check that the page shows the same code, and approve.
4. Amp then shows its own first-run pages, about five, before its prompt.

- Amp keeps its files in the home folder on the sandbox, `/data/home`, which a pause or a stop keeps: the CLI in `~/.amp`, its settings in `~/.config/amp` and its data in `~/.local/share/amp`.
- Amp keeps each thread at ampcode.com. Closing the terminal ends `amp` on the sandbox, unlike Herdr. `amp threads continue` goes on with a thread.
- To run Amp threads without your computer, each on its own sandbox, set up [Amp orbs](amp-orbs.md).
- Amp updates itself in the background, in `~/.amp/bin`, so the link follows. `amp update` updates it at once. InstaADE never updates Amp.

On your computer, InstaADE needs only the OpenSSH client, as for Herdr. Settings shows its version next to Amp. Without it, nothing wakes or changes, and InstaADE asks you to install the OpenSSH client.

Amp has no idle probe, so the sandbox sleeps by its terminals and CPU.

## Rex (macOS)

Rex runs a server on every machine it works on, and its app connects to that server. Over SSH, the app reaches the server through your OpenSSH config, so the server must already run there. Rex keeps its remote hosts in the app, and `rex hosts add` does not add to that list. So InstaADE sets up the server on the sandbox and writes its host, and you add the host in Rex once:

1. **Install Rex** wakes the sandbox. When the sandbox has no `rex`, InstaADE runs Rex's install script, `https://pkgs.superlogical.com/rex/install.sh`, with `--user`. It puts the newest Rex in `~/.local/bin/rex` and needs no sudo. The download stops after 60 seconds and the install script after 5 minutes. When the download fails, the error ends with "Could not download Rex's install script." When the script fails or runs out of time, the error shows its last 3 lines and one line that says which.
2. It runs `rex server install`. This enables `rex.socket`, a systemd user unit that starts the server when the app connects, and turns on lingering, so the socket listens from boot. Once the server answers, the sandbox gets `rex` in its mark. InstaADE asks it about once a second, and each ask stops after 5 seconds. When it does not answer within 30 seconds in all, the error says "The Rex server did not start." Reading Rex's version afterwards stops after 5 seconds.
3. InstaADE writes the sandbox as a host in `~/.ssh/instabox/config`, the same host as for [Orca](#orca), with the same `Include` line, token renewal and cleanup. Then it copies `ssh://instabox-<name>` and starts Rex. The address holds no token: ssh reads the login from the host.
4. In Rex, open **Settings**, click **Remote Hosts**, then **Add Remote Host…**. Paste the address as the **URL** and click **Add**. Rex keeps the host. The sandbox shows this as its [next step](#next-steps), whose **Copy** copies the address.

**Open in Rex** wakes the sandbox, writes the host, copies the address and starts Rex. It runs no setup on the sandbox. **Reconnect** runs the setup again: it installs nothing while Rex is there, and `rex server install` keeps a server with sessions running, so its agents go on.

### Going straight to the sandbox's session

Rex takes requests from its CLI only while **Remote Control** is on, in Rex's **Settings** → **General**. It is off by default. After each Open, Install or Reconnect in Rex, once Rex started, InstaADE uses the `rex` CLI inside Rex.app. The Open does not wait for it.

- **Remote Control on, and Rex lists the sandbox's host:** Rex connects to the host and shows the sandbox's own session. That is the session named after the sandbox. When the sandbox has none, Rex makes it in `/data/home`. The sandbox's step then goes, as after **Done**.
- **Remote Control on, and Rex does not list the host:** Rex opens **Add Remote Host…**. The address is already copied, so you paste it as the **URL** and click **Add**. The step shows again, also after a **Done**, and says this.
- **Remote Control off:** Rex only starts. The step, while it shows, says to turn Remote Control on.

InstaADE finds the host in `rex hosts list` by its address, `ssh://instabox-<name>`. It asks Rex for the session through the sandbox's Rex server, as Rex does not find the session through the server on your Mac. On that server it finds your Rex by your Mac's name. When Rex on another Mac with the same name is connected to the sandbox too, InstaADE does not guess which one is yours, and shows no session. Each `rex` call stops after 20 seconds. InstaADE waits up to 30 seconds for Rex to start and up to 45 seconds for Rex to connect to the sandbox, and stops after 90 seconds in all. A failure goes to the log only, without the SSH token, which an ssh error can name. One request runs at a time for each sandbox, so a second Open meanwhile makes no second session.

InstaADE never updates or restarts a Rex the sandbox already has: its server may be running agents.

Rex reads the host, which holds an SSH token, so InstaADE starts only the real Rex app: Rex in `/Applications` or `~/Applications`. Its bundle identifier must be `com.superlogical.rex`, and `codesign` must find it signed with Superlogical's Developer ID (team `AG92C3PT77`). InstaADE checks this when it looks for Rex, again before it wakes, creates or marks a sandbox for Rex, and again after the wake, right before it makes or loads the token. Rex's app is for macOS 15 and later on Apple silicon. So InstaADE lists Rex only on a Mac with Apple silicon and macOS 15 or later, also when InstaADE's Intel build runs there under Rosetta. It does not list Rex on an Intel Mac, on an older macOS or on Windows.

Rex has no idle probe. Its agents run in terminals of the Rex server on the sandbox, so the sandbox sleeps by its terminals and CPU, as with Herdr. A Rex that stays connected, with idle sessions, does not keep the sandbox awake.

## OpenCode (macOS)

InstaADE works with OpenCode 2 only. OpenCode 2 runs one background server on each machine, and its desktop app connects to it. **Add SSH server** in the app runs `ssh` with your OpenSSH config, finds the server that runs on the host, of any version, and reaches it through an SSH tunnel. So InstaADE runs the server on the sandbox and writes its host, and you add the host in OpenCode once:

1. **Install OpenCode** wakes the sandbox and installs OpenCode 2 at your app's version, from OpenCode's GitHub release for Linux, in `/opt/opencode/<version>`. It checks the download against the release's `SHA256SUMS` first. When the sandbox has a newer OpenCode 2, it keeps that one: it never goes back to an older version. The download stops after 10 minutes.
2. It removes OpenCode 1, which the standard sandbox gets from npm (`opencode-ai`), and links `/usr/local/bin/opencode` to OpenCode 2. OpenCode 2 reads OpenCode 1's `opencode.json` and keeps its sessions.
3. It runs the server as the `opencode-instabox` service. The service runs `opencode serve --service` in a login shell, so the server finds your tools on your PATH. The server listens on `127.0.0.1:49374` only, with OpenCode's own password, starts at boot and restarts when it fails. It is the background server `opencode` commands on the sandbox use. A server that `opencode service start` left running stops first. Once the server answers, the sandbox gets `opencode` in its mark. When it does not answer within 60 seconds, the error says "The OpenCode server did not start". It also runs the proxy for a browser or a phone (below) as the `opencode-instabox-proxy` service, on `127.0.0.1:49375`.
4. InstaADE writes the sandbox as a host in `~/.ssh/instabox/config`, the same host as for [Orca](#orca), with the same `Include` line, token renewal and cleanup. Then it copies the host name, `instabox-<name>`, and starts OpenCode. The host name holds no token: ssh reads the login from the host.
5. In OpenCode, open **Settings** → **Servers** → **Add server** → **Add SSH server**. Paste the host name and click **Add server**. OpenCode keeps the server. The sandbox shows this as its [next step](#next-steps), whose **Copy** copies the host name.

**Open in OpenCode** wakes the sandbox, writes the host, copies the host name and starts OpenCode. On the sandbox it only brings the probe up to date, in the background. **Reconnect** runs the setup again: it installs OpenCode 2 at your app's version when the sandbox has an older one, and restarts the server on it only while no session works. A server at work keeps its version until the next **Reconnect**. When a server that InstaADE did not start works on a session, the setup stops and says so, so its agents go on.

OpenCode reads the host, which holds an SSH token, so InstaADE starts only the real OpenCode app: OpenCode in `/Applications` or `~/Applications`. Its bundle identifier must be `ai.opencode.desktop`, and `codesign` must find it signed with Anomaly Innovations' Developer ID (team `5NZ4Q7NXJ4`). InstaADE checks this when it looks for OpenCode, again before it wakes, creates or marks a sandbox for OpenCode, and again after the wake, right before it makes or loads the token. OpenCode's beta and dev builds have identifiers of their own, and InstaADE does not list them.

### OpenCode in a browser or on a phone

A sandbox OpenCode is on has three more actions while OpenCode is picked, in its … menu and its details:

- **Open OpenCode in browser** opens the OpenCode server on the sandbox, its own web UI, in your default browser, signed in.
- **Pair a phone** shows a QR code to scan with your phone's camera, and the link to open on the phone instead. The phone's browser opens OpenCode, signed in. **New link** makes another. The link stays in that dialog: it never enters the app's state.
- **Copy pairing link** copies a new link for another OpenCode app: in its **Settings** → **Servers** → **Add server**, paste it as the **Pairing link**. That app then reaches the sandbox over HTTPS, without SSH. Like Paradev's address, the link is cleared from the clipboard a minute later.

Each one wakes the sandbox, publishes port 49375, and runs `opencode pair --url <published port>` on the sandbox, which makes a link `<published port>/auth/connect/<code>`. When the server is stopped, it starts the `opencode-instabox` service first.

Port 49375 is InstaADE's proxy in front of the server, the `opencode-instabox-proxy` service, which the setup installs. instabox's public port tells the server it is `127.0.0.1:<port>`, while a browser names the public origin, `https://49375-<id>.<domain>`, on each change it makes. OpenCode takes a pairing link's sign-in only from a request whose origin matches, so it would refuse every change: a prompt, a connected provider. The proxy sends the published origin, which the pairing step records in `~/.local/share/opencode-instabox/origin`, and that one only, to the server as its own. A page from any other origin, such as another port of the sandbox, is refused as before. A link works once, for 5 minutes. It signs the browser in with a cookie of OpenCode's own, which lasts up to 400 days.

- The published port is open to anyone with its address, so the server answers only a browser that signed in by a link, or a client with its password. A sandbox with a browser or a phone connected stays awake.
- They leave the SSH server you added in OpenCode as it is.

### Claude and Codex in OpenCode

OpenCode on the sandbox uses its own sign-ins, not those of T3:

- **Claude:** in **Settings** → **Providers**, connect **Claude Agent**. It uses Claude Code's login on the sandbox (`claude auth login`), and stores no secret of its own. Each **Connect** adds another account to the list, so connect it once.
- **Codex:** connect **OpenAI** with **Codex device code**: it shows a code to enter at OpenAI from any device. **Sign in with ChatGPT** sends your browser back to `127.0.0.1` on the sandbox, which only works in a browser on the sandbox itself. OpenCode does not use Codex's own login.

### The OpenCode probe

OpenCode's server runs its agents without a terminal, so the setup also installs an activity probe in `/usr/local/lib/instabox/activity.d/opencode`. The probe reads the server's address and password from OpenCode's registration, `~/.local/state/opencode/service.json`, and asks only a server on `127.0.0.1`.

- A session keeps the sandbox awake while it works (`/api/session/active`).
- A session that waits for your permission or answer does not, so a question you forgot does not keep the sandbox awake.
- Without a running server, or with no session at work, the probe says idle.

## Several ADEs on one sandbox

A sandbox can have several ADEs, and its details list each one with **Open**. The sandbox's metadata records which ADEs it has, in a form older releases (named Instabox) still read. [ADEs and the sandbox mark](../DEVELOPMENT.md#ades-and-the-sandbox-mark) has the rules.
