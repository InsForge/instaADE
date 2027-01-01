# GPU sandboxes

A GPU sandbox is a Linux sandbox with one or more NVIDIA GPUs, CUDA and PyTorch. It needs the Pro plan or higher. See the [instabox docs](https://instabox.sh/docs/machines/gpu) for what is on it.

<p>
  <img src="images/gpu-new.png" alt="New sandbox with GPU picked" width="200">
  <img src="images/gpu-list.png" alt="A GPU sandbox that runs and one that waits in line" width="200">
  <img src="images/gpu-details.png" alt="The details of a GPU sandbox" width="200">
</p>

Click **New sandbox**, then **GPU**, and pick the GPU. Its price is the one instabox names, for all the GPUs of the sandbox, on top of vCPU and memory. You pay only while the sandbox runs. You can also start from one of your GPU snapshots, which keeps the type of GPU it was saved with.

When no GPU is free, the sandbox waits in line for up to 24 hours and starts by itself. Its row shows its place. Waiting costs nothing. **Leave queue** takes it out; a new sandbox that never ran is deleted then, unless it comes from a snapshot. The same goes for a stopped sandbox that you start.

## What is different from Linux

- Each GPU has its own sizes, most of them just one. The size cannot change later. For more GPUs, save a snapshot and create a sandbox with more of them from it.
- Some GPUs, such as the RTX 4090 and RTX 5090, cannot pause. **Stop** takes the place of **Pause**, and auto sleep stops the sandbox: its files stay, and what runs on it ends. The form says so when you pick one.
- Auto sleep also watches the GPU, so a job on it keeps the sandbox awake.

## What works on one

- T3 Code, cmux, Orca, Paseo, Herdr and Amp. Paradev and Rex need systemd, which most GPU sandboxes lack, so they are not available yet. See [T3 Code on a GPU sandbox](ades.md#on-a-gpu-sandbox).
- SSH, the terminal, Claude Code, Codex and GitHub's CLI, as on Linux.
