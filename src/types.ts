// Mirrors the Rust `AppState` (src-tauri/src/app.rs). Both test suites read src/fixtures/state.json.

export type ViewState =
  | "creating"
  | "running"
  | "paused"
  | "stopped"
  | "waking"
  | "pausing"
  | "error"
  | "deleting";

/** An ADE's id. */
export type AdeId = "t3" | "cmux" | "orca" | "paradev" | "paseo" | "herdr" | "amp" | "rex";

export type ErrorKind =
  | "freeLimit"
  | "cooldown"
  | "t3Busy"
  | "ownT3"
  | "setup"
  | "signedOut"
  | "timeout"
  | "macPower"
  | "api"
  | "other";

/** Every command error, state.error and progress.error. */
export interface ErrorView {
  kind: ErrorKind;
  message: string;
  /** cooldown: minutes left. */
  minutes?: number;
  /** api: the API's error code. */
  code?: string;
}

export interface OrgView {
  id: string;
  name: string;
  tier: string;
  personal: boolean;
}

/** A sandbox of Amp orbs: the always-on provider, or an orb that runs one Amp thread. */
export type SandboxRole = "ampOrbProvider" | "ampOrb";

export interface SandboxView {
  id: string;
  name: string;
  state: ViewState;
  size: string;
  /** T3 was paired with it from this computer. cmux, Orca, Paradev, Paseo, Herdr, Amp and Rex never set it. */
  connected: boolean;
  /** The ADEs set up on the sandbox (its mark), in the order they were added. */
  ades: AdeId[];
  /** It has no T3 of InstaADE's, and the user's own runs there, in reach of T3 Connect. null: not
   * looked for yet in this run (`remembered.withRemembered` fills it in). */
  ownT3: boolean | null;
  t3Version: string | null;
  free: boolean;
  autoSleep: { seconds: number | null; label: string };
  runLeftMinutes: number | null;
  cooldownMinutes: number | null;
  /** The sandbox's T3 is behind the desktop's and the update was deferred or failed: offer [Update]. */
  updatePending: boolean;
  /** The sandbox's T3 is newer than the desktop's: offer "Update T3 Code on this computer", never [Update]. */
  desktopBehind: boolean;
  /** Amp orbs' provider or one of its orbs: Amp runs it, no ADE connects to it. */
  role: SandboxRole | null;
  /** What only a macOS sandbox has; null for Linux. */
  mac: MacView | null;
  /** A Windows sandbox: everything of a Linux one, its own sizes, and a desktop. */
  windows: boolean;
  /** What only a Linux sandbox with a GPU has. Its size cannot change. */
  gpu: GpuView | null;
}

/** A sandbox's GPU and its place in line (Rust: `sandbox::view::GpuView`). */
export interface GpuView {
  /** Such as "T4", or "2 × T4". */
  name: string;
  /** It stops in place of pausing, also when idle. */
  stops: boolean;
  /** Set while it waits in line for a free GPU. position: 1 is next; null when not known. */
  queue: { position: number | null } | null;
  /** Its last wait in line ended with no GPU. */
  queueExpired: boolean;
}

/** perMinute: no minimum. minimum: cheaper by the hour, paid for at least 24 hours. */
export type MacBilling = "perMinute" | "minimum";

/** A macOS sandbox's lease, schedule and place in line (Rust: `sandbox::view::MacView`). */
export interface MacView {
  /** "Mac" or "Mac Large". */
  sizeName: string;
  billing: MacBilling;
  /** What the lease it has costs; null without one. */
  hourUsd: number | null;
  minuteUsd: number | null;
  /** The end of its 24-hour minimum, while it lies ahead: until then a stop or delete saves nothing. */
  minimumEndsAt: string | null;
  stopsAt: string | null;
  deletesAt: string | null;
  /** That stop or delete waits for the end of the minimum, so the user can cancel it. */
  canCancel: boolean;
  /** Set while it waits in line for a free Mac. position: 1 is next; null when not known. */
  queue: { position: number | null } | null;
  /** Its last wait in line ended with no Mac. */
  queueExpired: boolean;
  /** Its next start must name how it is paid. */
  needsBilling: boolean;
}

/** What New sandbox offers for Windows, besides what it shares with Linux. */
export interface WindowsOffer {
  /** False when the workspace's plan has no Windows. */
  allowed: boolean;
  sizes: SizeChoice[];
  snapshots: SnapshotView[];
  /** What the license adds for each vCPU and hour, when the API tells. */
  licenseVcpuHourUsd: number | null;
}

/** What a new GPU sandbox can be (Rust: `sandbox::view::GpuOffer`). */
export interface GpuOffer {
  /** The plan includes GPUs. */
  allowed: boolean;
  /** Each GPU type with each count it can have, the cheapest first. gpu: what the create asks for,
   * such as "t4" or "t4:2". hourUsd: of all its GPUs, on top of vCPU and memory. */
  choices: { gpu: string; name: string; hourUsd: number; stops: boolean; sizes: SizeChoice[] }[];
  /** gpu and size: what it was saved from. A sandbox from it keeps the GPU type. */
  snapshots: (SnapshotView & { gpu: string; size: string })[];
}

/** A size a new Mac can have, and its prices. */
export interface MacSize {
  name: string;
  vcpus: number;
  memMiB: number;
  diskGiB: number | null;
  /** null: no per-minute plan. */
  minuteUsd: number | null;
  hourUsd: number;
  minimumUsd: number;
  minimumHours: number;
}

/** What a new macOS sandbox can be (Rust: `sandbox::view::MacOffer`). */
export interface MacOffer {
  /** The plan includes Macs. */
  allowed: boolean;
  /** The smallest first. */
  sizes: MacSize[];
  /** largeOnly: a snapshot of a Mac Large, which starts only on one. */
  snapshots: { id: string; name: string; largeOnly: boolean }[];
}

export interface SizeChoice {
  vcpus: number;
  memMiB: number;
  label: string;
}

export interface SleepChoice {
  seconds: number;
  label: string;
}

/** An ADE whose desktop app runs on this computer (cmux and Paradev are macOS only). */
export interface AdeView {
  id: AdeId;
  name: string;
  shortName: string;
  /** The desktop app's version; null when it is not found on this computer. For Herdr and Amp,
   * which run on the sandbox, the OpenSSH client's, such as "OpenSSH 10.3p1". */
  version: string | null;
  downloadUrl: string;
  /** The ADE's own app that Open uses in place of the terminal (Herdr Desktop), when a copy with
   * its identifier is on this computer, whether or not it passes its check. null when it is
   * not, and for every ADE without one. */
  app: AppView | null;
}

/** A terminal ADE's own app on this computer, as the back end last found it (Rust:
 * `app::AppView`). Being here and passing the check are apart: Open uses only a verified app,
 * and one that is not makes Open fail, so the terminal must stay one click away. */
export interface AppView {
  /** Such as "Herdr Desktop". */
  name: string;
  /** The version its bundle names; null when it does not read. */
  version: string | null;
  /** It passes its check (identifier and signature), so Open uses it. */
  verified: boolean;
}

export interface SnapshotView {
  id: string;
  name: string;
  /** The one size a sandbox from it can have. Absent: any of the offer. */
  onlySize?: SizeChoice;
}

export interface McpStatus {
  /** null: the claude CLI is not installed. */
  claudeCode: boolean | null;
  codex: boolean | null;
}

/** The old app (Instabox.app) left next to this one, offered to move to the Trash. */
export interface OldAppView {
  paths: string[];
}

/**
 * A sandbox T3 Code saved with its published port, which it should reach through the local T3
 * proxy instead (Rust: `app::T3SwitchView`). The pairing URL to paste is never here:
 * copyT3SwitchUrl copies a new one.
 */
export interface T3SwitchView {
  id: string;
  name: string;
  /** The route T3 Code saved: the sandbox's published T3 port. */
  oldAddress: string;
  /** The route T3 Code adds: the proxy, http://localhost:<port>. */
  newAddress: string;
}

/**
 * What the user does next in an ADE's app for one sandbox, until they click Done or the back
 * end takes it off, such as once Paradev's host runs (Rust: `app::NextStepView`). Facts only:
 * `NextSteps.tsx` words them.
 */
export interface NextStepView {
  sandboxId: string;
  ade: AdeId;
  /** The alias of the sandbox's SSH host (Orca, Paseo, Herdr Desktop, Rex). null for Paradev. */
  alias: string | null;
  /** What the user adds the host by in the app (ssh://<alias> in Paseo and Rex). It holds no token. */
  address: string | null;
  /** What the ADE's app last said about the host while InstaADE follows the step (Orca). ready: a
   * project is ready on it, so every step is done. null: not followed. */
  seen: "notListed" | "listed" | "connected" | "ready" | null;
  /** Paradev's addRepo once its host runs: sign GitHub in on the sandbox, which also gives git
   * there a name and email, then bring a repo. Herdr's installCore when Herdr Desktop has no
   * herdr-core yet. Rex's allowControl when its Remote Control is off, so Open cannot show the
   * sandbox's session there, and addHostShown when Rex opened Add Remote Host… because it does
   * not list the sandbox. null: the ADE's first step. */
  kind: "addRepo" | "installCore" | "allowControl" | "addHostShown" | null;
  /** addRepo: the repo the user chose in InstaADE and how its clone goes. null: none chosen
   * yet, or the user cancelled. */
  repo: RepoStepView | null;
  /** The ADE the switcher picked when the step came; null: No ADE. The step shows only while
   * the switcher picks its own ADE or this one (`ades.stepShows`). */
  cameIn: AdeId | null;
}

/**
 * The repo the user chose on Paradev's repo step (Rust: `app::RepoStepView`). cloning:
 * Paradev's CLI finds, clones or imports it on the host. ready: Paradev opened it; the step
 * stays until Done. failed: the user chooses again.
 */
export interface RepoStepView {
  /** owner/name on GitHub. */
  fullName: string;
  status: "cloning" | "ready" | "failed";
  /** failed: why. */
  error: ErrorView | null;
}

/** A repo the user can open, as GitHub's CLI on the sandbox lists it (Rust: `repos::RepoView`). */
export interface GitHubRepo {
  /** owner/name. */
  fullName: string;
  private: boolean;
  fork: boolean;
  /** When GitHub last saw it change, such as 2026-11-30T22:47:30Z. */
  updatedAt: string;
}

/**
 * What the app knows of GitHub's CLI on a sandbox. missing: the sandbox has no GitHub CLI.
 * starting: a sign-in started, and gh has not printed its code yet. stopping: the user
 * cancelled it, and gh has not stopped yet. signing: it waits for the user on GitHub's page.
 */
export type GithubStatus = "missing" | "signedOut" | "starting" | "stopping" | "signing" | "signedIn";

/**
 * GitHub on one sandbox the list shows, as the app last checked it (when its details open, or
 * after a connect or create) or while it signs in (Rust: `app::GithubView`). It never holds the
 * token, which stays on the sandbox.
 */
export interface GithubView {
  sandboxId: string;
  status: GithubStatus;
  /** signedIn: the account gh uses, when its config names one. */
  login: string | null;
  /** signing: the one-time code to enter on GitHub's page, and that page. */
  code: string | null;
  url: string | null;
  /** signing: the app put the code on this computer's clipboard. */
  copied: boolean;
  /** signedIn just now, from the app: the git identity commits use. The block shows it until Done. */
  commitsAs: { name: string; email: string } | null;
  /** The user clicked Later: the block offers the sign-in on this sandbox no more. The details still do. */
  later: boolean;
}

/** step: connecting | creating | waking | installing | pairing | done */
export interface ProgressView {
  /** create: a new sandbox. connect: one that exists. */
  kind: "create" | "connect";
  step: string;
  /** Set once the sandbox exists; Retry calls connect_sandbox with it and ade. */
  machineId: string | null;
  /** The ADE being set up; null for a create without one. */
  ade: AdeId | null;
  error: ErrorView | null;
}

/**
 * idle: nothing to say yet. checking, upToDate, checkFailed: Check for updates. available: offer
 * Update. downloading, installing: the app restarts when done. failed: offer Retry.
 */
export type UpdateStep = "idle" | "checking" | "upToDate" | "checkFailed" | "available" | "downloading" | "installing" | "failed";

/** This build's version and its updates (Rust: `updater::UpdateView`). */
export interface UpdateView {
  current: string;
  /** False in dev and preview builds: they never update. */
  enabled: boolean;
  step: UpdateStep;
  /** The newer version on offer, from available on. */
  version: string | null;
  /** downloading: how far, once the size is known. */
  percent: number | null;
  /** checkFailed, failed: why. */
  error: ErrorView | null;
}

/** What a setup or a removal of Amp orbs is doing now. */
export type OrbsStep = "creating" | "installing" | "removing";

/** What the Amp orbs provider sandbox said when the app last asked (`amp-orbs status`). */
export interface ProviderStatus {
  version: number;
  /** Amp is signed in on the provider. */
  signedIn: boolean;
  /** Amp's provider token is saved on the provider. */
  tokenSaved: boolean;
  /** systemd's state of the provider service: "active" when it runs. */
  service: string;
  image: {
    status: "none" | "building" | "ready" | "failed";
    snapshot: string | null;
    finishedAt: string | null;
    error: string | null;
  };
  keyId: string | null;
  keyExpires: string | null;
}

export interface OrbsView {
  /** The workspace may run Amp orbs: a paid plan with always-on sandboxes. */
  allowed: boolean;
  step: OrbsStep | null;
  /** The provider sandbox status came from. */
  providerId: string | null;
  status: ProviderStatus | null;
}

export interface AppState {
  signedIn: boolean;
  /** From launch until the back end has read the saved sign-in: signedIn is not known yet, so
   * neither the sign-in nor the list shows. */
  starting: boolean;
  login: string | null;
  signInCode: string | null;
  orgs: OrgView[];
  orgId: string | null;
  tier: string;
  /** The desktop T3 Code version. The same as T3's entry in ades. */
  t3: string | null;
  ades: AdeView[];
  sandboxes: SandboxView[];
  sizes: SizeChoice[];
  sleepChoices: SleepChoice[];
  snapshots: SnapshotView[];
  /** null: no macOS sandboxes to offer. */
  mac: MacOffer | null;
  /** null: no Windows sandboxes to offer. */
  windows: WindowsOffer | null;
  /** null: no GPU sandboxes to offer. */
  gpu: GpuOffer | null;
  mcp: McpStatus;
  progress: ProgressView | null;
  oldApp: OldAppView | null;
  /** The guide that moves a sandbox to the local T3 proxy, while it shows. */
  t3Switch: T3SwitchView | null;
  /** The next steps that wait for the user, at most one for each sandbox and ADE. */
  nextSteps: NextStepView[];
  /** GitHub on the sandboxes the list shows, for those the app checked or signs in. */
  github: GithubView[];
  /** Amp orbs in the selected workspace. */
  orbs: OrbsView;
  error: ErrorView | null;
  startAtLogin: boolean;
  update: UpdateView | null;
}
