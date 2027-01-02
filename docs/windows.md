# Windows sandboxes

A Windows sandbox runs Windows Server 2025. It needs the Pro plan or higher, and its license is billed on top of vCPU and memory while it runs: the form shows the price. See the [instabox docs](https://instabox.sh/docs/machines/windows) for what is on it.

<p>
  <img src="images/windows-new.png" alt="New sandbox with Windows picked" width="200">
  <img src="images/windows-details.png" alt="The details of a Windows sandbox" width="200">
</p>

Click **New sandbox**, then **Windows**. Pick a size, or start from one of your Windows snapshots. Newer snapshots have only the size they were saved with. The sandbox then pauses, resumes, resizes and sleeps like a Linux sandbox. **Open desktop** in its details opens its screen in the instabox dashboard.

## What works on one

- [T3 Code](ades.md#on-windows). The other ADEs are not available on Windows yet.
- SSH and the terminal, in Git Bash.
- Claude Code, Codex and GitHub's CLI. A new sandbox has none of them, so the first sign-in installs each with `winget`.

On Windows, auto sleep goes only by CPU, the desktop and open connections. It does not ask T3 or an agent whether it is busy. An agent that waits quietly for a long time does not keep the sandbox awake by itself.
