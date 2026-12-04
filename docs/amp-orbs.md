# Amp orbs on instabox

An [Amp orb](https://ampcode.com) is a sandbox where an Amp thread runs without your computer. Amp starts it, pauses it and deletes it through an orb provider. InstaADE makes your instabox workspace an orb provider: each Amp thread then runs on its own instabox sandbox.

InstaADE does this in one click. It needs no change to instabox or to Amp.

## What you need

- A paid instabox plan. The provider sandbox runs all the time, and the Free plan pauses every sandbox after 30 minutes. See [pricing](https://instabox.sh/pricing).
- An Amp account.
- To be an owner or admin of the workspace. Setup and removal manage an instabox key of the workspace, and only owners and admins can do that.

## Set it up

1. In Amp mode, click **Set up Amp orbs** on the offer above the list. You can also go to **Settings** → **Amp orbs** → **Set up**.
2. Read the steps and the costs, then click **Set up Amp orbs**.
3. InstaADE makes the provider sandbox and installs the provider on it. A terminal then opens on the provider.
4. In the terminal, open the link Amp shows, sign in, and check the code. The terminal adds instabox to Amp as your default orb provider. You copy no token.
5. Wait for the orb image. The first build takes about 5 minutes. The page ticks each step as it finishes.
6. In Amp, pick **instabox** as the orb provider of a thread.

The page checks the provider every 10 seconds until it is connected and its image is built. **Repair** runs the install again, for example after an error. **Check again** reads the status now.

## What runs where

| Where | What |
| --- | --- |
| Provider sandbox `amp-orb-provider` | The smallest size of your plan, auto sleep off. It runs `amp orb provider` as the systemd service `amp-orb-provider`, with `/usr/local/bin/amp-orbs` as its dispatch program. It runs with the token that Amp made for the instabox provider at sign-in, kept in `/var/lib/amp-orbs/provider-token` (mode 0600). |
| One orb sandbox per thread `amp-t-<thread id>` | 4 vCPU / 8 GB, or the largest size of your plan below that. An orb from a project's snapshot keeps that snapshot's size. Auto sleep is off: Amp pauses it. Amp runs on it as `user`. |
| Snapshots `amp-orb-base-<time>` | The orb image: Amp's official orb image, imported with `instabox snapshot import`. The `amp-orb-image.timer` imports it again each day. InstaADE keeps the newest one. |
| Snapshots `amp-orb-snap-<project>-<time>-<tag>` | A project's saved orb, when Amp asks to save it on pause. The random tag gives each pause its own snapshot, also when two orbs of a project pause in the same second. The next orb of that project starts from the newest. A pause deletes only the older ones. |
| The instabox key `Amp orbs` | A workspace key with read, write and delete on sandboxes and snapshots. It is good for 365 days. Only the provider has it, in `/etc/amp-orbs/key`, which only root reads. systemd hands it to the provider's services. The installers that setup runs never get it. |
| Tools on the provider | The instabox CLI at the version InstaADE pins, installed only when its npm tarball has the hash InstaADE knows. Amp's CLI from npm, which checks it against the registry's hash. Amp's CLI is not pinned: Amp's server and CLI change together. |
| This computer | Nothing runs here. InstaADE only sets the provider up, shows its status and removes it. |

### What the dispatch program does

Amp runs `amp-orbs` with `ORB_OPERATION` set to one of:

- **spawn**: finds the orb sandbox of the thread, or creates it from the project's snapshot, else from the newest base snapshot. It resumes or starts a paused or stopped orb. Then it starts `amp orb bootstrap` on the orb.
- **pause**: saves a snapshot when Amp asks for one, then pauses the orb. instabox cannot save a paused sandbox, so a paused orb wakes first.
- **delete**: deletes the orb sandbox.

Each orb sandbox carries `instabox-role=amp-orb` and `amp-orb-id=<thread id>` in its metadata. The program never touches a sandbox without both, also when its name matches.

### In InstaADE

- The list shows the provider and the orbs with their role: **Amp orbs provider · always on**, **Amp orb · working on a thread** or **Amp orb · paused by Amp**.
- **Open thread** opens the orb's thread at ampcode.com.
- Orbs have no ADE, power or delete in InstaADE. Amp manages them. **Look inside** opens a terminal on one.
- The tray menu leaves out the provider and the orbs.

## Costs

Prices are from [instabox pricing](https://instabox.sh/pricing): $0.004 per vCPU-hour and $0.00225 per GiB-hour.

- The provider, 2 vCPU / 4 GB, runs all the time: about $12 a month.
- Each orb bills like any sandbox. A 4 vCPU / 8 GB orb costs $0.034 an hour while it runs.
- Snapshots use storage. InstaADE keeps one base snapshot, and one snapshot of each project.

## The instabox key

The key renews itself in its last 30 days. InstaADE reads the provider's status when it lists the provider, twice a day while it runs, and on the Amp orbs page. A read in the last 30 days makes a new key, installs it, and revokes the old one. **Repair** also makes a new key.

InstaADE finds the old keys by their name, `Amp orbs`, in the workspace's key list, not on the provider. So it revokes them also when the provider cannot answer. A new key replaces them only once it is installed. When an old key stays valid, InstaADE says so, and **Repair** tries again.

If InstaADE does not run in those 30 days, the key expires and Amp cannot start orbs. Open the Amp orbs page and click **Repair**.

## Remove it

1. Delete the threads of the orbs in Amp first. Amp then deletes their sandboxes.
2. On the Amp orbs page, click **Remove Amp orbs**, then **Confirm remove**.

InstaADE refuses while orb sandboxes are left. Then it does these steps in order:

1. It stops the provider's service, so Amp can start no new orb. Then it reads the sandboxes from the API again. If Amp started an orb meanwhile, InstaADE starts the service again and refuses.
2. It deletes the import builder and every `amp-orb-base-` and `amp-orb-snap-` snapshot of the workspace, with your sign-in.
3. It revokes every `Amp orbs` key of the workspace.
4. It deletes the provider sandbox.

Each step must succeed before the next one starts. If one fails, click **Remove Amp orbs** again: it finishes what is left, also after the keys are revoked. instabox stays in Amp as a provider until you remove it there.

## Limits

- One provider per workspace. To use another workspace, pick it in the list's footer and set it up there.
- The orb image is linux/amd64.
- The dispatch program gives up on spawn and delete after about 5 minutes, and on a pause with a snapshot after about 10 minutes. A slower wake or save fails that operation in Amp.
- Amp's orb provider API can change. The program follows Amp's dispatch interface: `ORB_OPERATION`, `ORB_ID`, `ORB_TOKEN`, `ORB_SNAPSHOT_ID`, `ORB_IMAGE` and `AMP_URL`.

## Troubleshooting

- **"Only an owner or admin of this workspace can set up Amp orbs"** (or **remove**): ask an owner or admin to do it.
- **The image failed**: click **Build again** on the setup step, or **Rebuild image** once connected. The log is `journalctl -u amp-orb-image` on the provider.
- **"Amp saved no new token for instabox"** in the sign-in terminal: Amp already has a provider named `instabox`, made elsewhere. Delete it in Amp's orb settings, then click **Open sign-in terminal** again.
- **Amp does not start orbs**: open the Amp orbs page. If a step is not ticked, click **Repair**. The provider's log is `journalctl -u amp-orb-provider`.
- **"A sandbox named amp-orb-provider is already in this workspace"**: InstaADE did not make that sandbox, so setup does not take it over. Rename or delete it, then set up again.
