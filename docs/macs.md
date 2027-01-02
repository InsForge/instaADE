# macOS sandboxes

A macOS sandbox ("a Mac") runs on a Mac that instabox leases to your workspace. It needs the Pro plan or higher. See the [instabox docs](https://instabox.sh/docs/machines/macos) for what is on it and for prices.

<p>
  <img src="images/mac-list.png" alt="Macs and Linux sandboxes in one list" width="200">
  <img src="images/mac-new.png" alt="New sandbox with macOS picked" width="200">
  <img src="images/mac-details.png" alt="The details of a Mac" width="200">
  <img src="images/mac-stop.png" alt="The question before a stop inside the 24-hour minimum" width="200">
</p>

## Create one

Click **New sandbox**, then **macOS**. Pick a size and how you pay:

- **Per minute**: you pay while the Mac runs.
- **24-hour minimum**: cheaper by the hour, but you pay for 24 hours at least, also when you stop or delete the Mac early. **Create Mac** works once you accept that.

The prices in the form come from instabox. You can start from one of your macOS snapshots. A snapshot of a Mac Large needs a Mac Large. You can also set environment variables: add them one by one, or paste a `.env` file into a name. InstaADE sends them with the create and does not store them.

When no Mac is free, the new one waits in line and starts by itself. Its row shows its place. **Leave queue** takes it out; a Mac that never ran is deleted then.

## What is different from Linux

- A Mac stops and starts. It does not pause or sleep on its own, and its size is fixed.
- Only **Start** starts a stopped Mac, since a start costs money. **Open in T3 Code** and SSH do not.
- Inside a 24-hour minimum, **Stop** and **Delete** ask when: at its end, as you pay until then either way, or now. You can cancel one that is scheduled.
- Once those 24 hours are over, the next **Start** asks how you pay.
- The menu bar menu cannot ask, so it has no **Stop** or **Start** when a question is due. Use the popover.
- **Open desktop** in its details opens the Mac's screen in the instabox dashboard.

## What works on one

- [T3 Code](ades.md#on-a-mac), [Herdr](ades.md#herdr) and [Amp](ades.md#amp). The other ADEs are not available on Macs yet.
- SSH, and the terminal.
- Claude Code and Codex. A new Mac has neither, so the first sign-in installs the agent. The sign-in runs in the Mac's desktop session, where the Keychain is. Over SSH the Keychain is locked, so an agent there may ask you to sign in again. Herdr and Amp do not have this: they run in the desktop session too.
- GitHub's CLI.
