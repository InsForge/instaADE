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
6. Start a thread on an orb. instabox is already your default orb provider.
   - On ampcode.com: in the new thread box, click **Orb** and pick `instabox` under **Self-Hosted**.
   - From the CLI: `amp -ox "your first message" --orb-provider instabox`. Add `--project <owner/repo>` to work in a repository.
   - To pick a size, add orb types first: see [Orb sizes](#orb-sizes).

The page checks the provider every 10 seconds until it is connected and its image is built. **Repair** runs the install again, for example after an error. **Check again** reads the status now.

<p>
  <img src="images/amp-orbs-setup.png" alt="The Amp orbs setup page: Paid plan ticked, then Provider sandbox, Sign in to Amp, Add instabox to Amp, Build the orb image and Connect to Amp" width="240">
  <img src="images/amp-orbs-connected.png" alt="The Amp orbs page once connected: the provider running at 2 vCPU / 4 GB, 1 orb running and 1 paused, the orb image updated today, the key renewing itself, and Open Amp, Rebuild image and Remove Amp orbs" width="240">
</p>

## What runs where

| Where | What |
| --- | --- |
| Provider sandbox `amp-orb-provider` | The smallest size of your plan, auto sleep off. It runs `amp orb provider` as the systemd service `amp-orb-provider`, with `/usr/local/bin/amp-orbs` as its dispatch program. It runs with the token that Amp made for the instabox provider at sign-in, kept in `/var/lib/amp-orbs/provider-token` (mode 0600). |
| One orb sandbox per thread `amp-<thread UUID>` | The size of the [orb type](#orb-sizes) the thread picked. Without orb types: 4 vCPU / 8 GB, or the largest size of your plan below that, and an orb from a project's snapshot keeps that snapshot's size. Auto sleep is off: Amp pauses it. Amp runs on it as `user`. |
| Snapshots `amp-orb-base-<time>` | The orb image: Amp's official orb image, imported with `instabox snapshot import`. The `amp-orb-image.timer` imports it again each day. InstaADE keeps the newest one. |
| Import builder `amp-orb-builder-<provider ID>` | The sandbox that `instabox snapshot import` makes for an import and deletes once it is done. Its name holds the provider's ID: the program and removal delete a builder only with this name and the import's mark, never an import of yours. |
| Snapshots `amp-orb-snap-<project>-<time>-<tag>` | A project's saved orb, when Amp asks to save it on pause. The random tag gives each pause its own snapshot, also when two orbs of a project pause in the same second. The next orb of that project starts from the newest. A pause deletes only the older ones. |
| The instabox key `Amp orbs` | A workspace key with read, write and delete on sandboxes and snapshots. It is good for 365 days. Only the provider has it, in `/etc/amp-orbs/key`, which only root reads. systemd hands it to the provider's services. The installers that setup runs never get it. |
| Tools on the provider | The instabox CLI at the version InstaADE pins, installed only when its npm tarball has the hash InstaADE knows. Amp's CLI from npm, which checks it against the registry's hash. Amp's CLI is not pinned: Amp's server and CLI change together. |
| This computer | Nothing runs here. InstaADE only sets the provider up, shows its status and removes it. |

### What the dispatch program does

Amp runs `amp-orbs` with `ORB_OPERATION` set to one of:

- **spawn**: finds the orb sandbox of the thread, or creates it from the project's snapshot, else from the newest base snapshot. It resumes or starts a paused or stopped orb. When the orb does not have the size of its orb type, instabox restarts it at that size. Then it starts `amp orb bootstrap` on the orb.
- **pause**: saves a snapshot when Amp asks for one, then pauses the orb. instabox cannot save a paused sandbox, so a paused orb wakes first.
- **delete**: deletes the orb sandbox.

Each orb sandbox carries `instabox-role=amp-orb` and `amp-orb-id=<orb ID>` in its metadata. The program never touches a sandbox without both, also when its name matches.

### In InstaADE

- The list shows the provider and the orbs with their role: **Amp orbs provider · always on**, **Amp orb · working on a thread** or **Amp orb · paused by Amp**.
- **Open thread** opens the orb's thread at ampcode.com.
- Orbs have no ADE, power or delete in InstaADE. Amp manages them. **Look inside** opens a terminal on one.
- The tray menu leaves out the provider and the orbs.

<p>
  <img src="images/amp-orbs-list.png" alt="The sandbox list in Amp mode: amp-orb-provider labeled Amp orbs provider, always on, with Status; and two orbs, one working on a thread and one paused by Amp, each with Open thread" width="240">
</p>

## Orb sizes

A thread can pick an orb type in Amp. The name of the type gives the size of its orb sandbox. To offer sizes:

1. In Amp's orb provider settings, open the **Edit** dialog of the `instabox` provider.
2. Under **Orb types**, add a name for each size from the table below, and select the default.
3. In a new thread, click **Orb**, pick `instabox` under **Self-Hosted**, then pick a type. From the CLI: `amp -ox "…" --orb-provider instabox --orb-size large`.

| Orb type | Orb sandbox |
| --- | --- |
| `small` | 2 vCPU / 4 GB |
| `medium` | 4 vCPU / 8 GB |
| `large` | 8 vCPU / 16 GB |
| `xlarge` or `xxlarge` | 16 vCPU / 32 GB |
| vCPUs x GB, such as `32x64` | That size |

- The names are those of Amp's own orb sizes. Case does not matter, and an `a1.` in front is fine.
- Your plan must allow the size. If it does not, the orb does not start, and the thread's setup log in Amp says why.
- A type with another name does not start an orb. The thread's setup log lists the names above.
- An orb starts at the size of its snapshot. When its type asks for another size, instabox restarts it at that size before Amp starts in it. The files stay. A new orb that cannot get its size is deleted.
- Amp does not let you rename a type once you save it. Deleting a type stops every thread on it.

An orb's details in InstaADE show the size it got:

<p>
  <img src="images/amp-orbs-orb.png" alt="An orb's details: Amp manages this sandbox, Open thread in Amp, status Paused, auto sleep Amp decides, size 8 vCPU / 16 GB, and a terminal to look inside" width="240">
</p>

## Costs

Prices are from [instabox pricing](https://instabox.sh/pricing): $0.004 per vCPU-hour and $0.00225 per GiB-hour.

- The provider, 2 vCPU / 4 GB, runs all the time: about $12 a month.
- Each orb bills like any sandbox. A 4 vCPU / 8 GB orb costs $0.034 an hour while it runs, and an 8 vCPU / 16 GB orb $0.068.
- Snapshots use storage. InstaADE keeps one base snapshot, and one snapshot of each project.

## The instabox key

The key renews itself in its last 30 days. InstaADE reads the provider's status when it lists the provider, twice a day while it runs, also for an [account](ades.md#several-accounts) it does not show, and on the Amp orbs page. It reads only the provider of the workspace the account is in, which after a start of InstaADE is the default one. When your provider is in another workspace, pick that workspace once in those 30 days. A read in the last 30 days makes a new key, installs it, and revokes the old one. **Repair** also makes a new key.

InstaADE finds the old keys by their name, `Amp orbs`, in the workspace's key list, not on the provider. So it revokes them also when the provider cannot answer. A new key replaces them only once it is installed. When an old key stays valid, InstaADE says so, and **Repair** tries again.

Two InstaADE apps can renew or repair at the same time, for example two admins of a team workspace. The provider installs one key at a time and keeps the newest one: the key that expires last. An app whose key is older revokes its own key. No app revokes a key newer than its own, so none revokes the key the provider uses.

If InstaADE does not run in those 30 days, the key expires and Amp cannot start orbs. Open the Amp orbs page and click **Repair**.

## In a team workspace

Every member of a team workspace can open a shell on each of its sandboxes, as on any sandbox there. The provider and the orbs are no exception. So every member can read:

- the provider's instabox key,
- the Amp sign-in of the person who connected the provider, and the provider's Amp token,
- the work of each thread on its orb.

Set up Amp orbs in a team workspace only if you trust its members with that.

A member who leaves the workspace keeps what they read. When someone leaves, click **Repair** on the Amp orbs page: InstaADE makes a new instabox key and revokes the old ones. InstaADE cannot replace the Amp sign-in or the Amp token for you.

## Remove it

1. Delete the threads of the orbs in Amp first. Amp then deletes their sandboxes.
2. On the Amp orbs page, click **Remove Amp orbs**, then **Confirm remove**.

InstaADE refuses while orb sandboxes are left. Amp deletes an orb only while the provider's service runs, so InstaADE first starts the service if it is stopped. Then it does these steps in order:

1. It stops the provider's service, so Amp can start no new orb, and marks the provider as being removed. While the mark lasts, a setup, **Repair** or key renewal in another InstaADE changes nothing on the provider. Then InstaADE reads the sandboxes from the API again. If Amp started an orb meanwhile, InstaADE starts the service again, clears the mark and refuses. If the service does not start, InstaADE says so: click **Remove Amp orbs** again to start it.
2. It deletes the provider's import builder, if one is left, and every orb snapshot of the workspace, with your sign-in. Orb snapshots are named `amp-orb-base-<time>` and `amp-orb-snap-<project>-<time>-<tag>`. A snapshot of yours whose name only starts alike, such as `amp-orb-base-backup` or `amp-orb-base-1800000000-0a1b2c3d`, stays. No orb starts from one either.
3. It revokes every `Amp orbs` key of the workspace. It lists them after step 1, so a key that another InstaADE made meanwhile goes too.
4. It deletes the provider sandbox.

Each step must succeed before the next one starts. If one fails, click **Remove Amp orbs** again: it finishes what is left, also after the keys are revoked. The mark of step 1 lasts 30 minutes, so **Repair** works again 30 minutes after a removal that did not finish. instabox stays in Amp as a provider until you remove it there. Delete it in Amp's orb settings before you set Amp orbs up again: Amp does not add a second provider named `instabox`.

## Limits

- One provider per workspace. To use another workspace, pick it in the list's footer and set it up there.
- The orb image is linux/amd64.
- An orb type sets only vCPUs and memory. It gives no GPU and no other image.
- The dispatch program gives up on spawn and delete after about 5 minutes, and on a pause with a snapshot after about 10 minutes. A slower wake, resize or save fails that operation in Amp.
- Amp's orb provider API can change. The program follows Amp's dispatch interface: `ORB_OPERATION`, `ORB_ID`, `ORB_TOKEN`, `ORB_SNAPSHOT_ID`, `ORB_IMAGE`, `ORB_TYPE` and `AMP_URL`.

## Troubleshooting

- **"Only an owner or admin of this workspace can set up Amp orbs"** (or **remove**): ask an owner or admin to do it.
- **The image failed**: click **Build again** on the setup step, or **Rebuild image** once connected. The log is `journalctl -u amp-orb-image` on the provider.
- **"Amp did not add the provider"** in the sign-in terminal, after Amp says `A provider named "instabox" already exists`: Amp still has `instabox` from an earlier setup, for example one you removed. Delete it in Amp's orb settings, then click **Open sign-in terminal** again. Its orb types go with it: add them to the new `instabox` again (see [Orb sizes](#orb-sizes)).
- **"Amp saved no new token for instabox"** in the sign-in terminal: Amp already has a provider named `instabox`, made elsewhere. Delete it in Amp's orb settings, then click **Open sign-in terminal** again.
- **"instabox does not know orb type …"** in the thread's setup log: the provider has an orb type with a name not in [Orb sizes](#orb-sizes). Amp cannot rename it, so add a type with a name from the table, and pick that one.
- **"Amp orbs are being removed from this workspace"** on setup or **Repair**: a removal runs, or one did not finish in the last 30 minutes. Click **Remove Amp orbs** to finish it, or click **Repair** once the 30 minutes are over.
- **Amp does not start orbs**: open the Amp orbs page. If a step is not ticked, click **Repair**. The provider's log is `journalctl -u amp-orb-provider`.
- **"A sandbox named amp-orb-provider is already in this workspace"**: InstaADE did not make that sandbox, so setup does not take it over. Rename or delete it, then set up again.
