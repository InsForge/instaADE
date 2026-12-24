import { useEffect, useState } from "react";
import { openSsh, orbsRebuildImage, orbsRefresh, orbsRemove, orbsSetUp, orbsSignIn } from "./api";
import type { Mode } from "./ades";
import { cap, Line, openExternal, StateDot, stateLabel } from "./common";
import type { Run } from "./common";
import { Check, Spinner, Terminal } from "./icons";
import type { AppState, ProviderStatus, SandboxView, ViewState } from "./types";

export const PROVIDER_NAME = "amp-orb-provider";
export const AMP_URL = "https://ampcode.com";
export const PRICING_URL = "https://instabox.sh/pricing";

/** The order in which `orbCounts` names the states of orbs. */
const ORB_STATES: ViewState[] = ["running", "paused", "creating", "waking", "pausing", "stopped", "error", "deleting"];

/** "2 running · 1 paused · 1 creating": how many orbs are in each state, empty ones left out. */
export function orbCounts(orbs: SandboxView[]): string {
  return ORB_STATES.map((st) => [st, orbs.filter((o) => o.state === st).length] as const)
    .filter(([, n]) => n > 0)
    .map(([st, n]) => `${n} ${stateLabel(st).toLowerCase()}`)
    .join(" · ");
}
const CARD_DISMISSED = "instaade.ampOrbsCardDismissed";

/** Hourly prices of a running sandbox (instabox pricing). */
const VCPU_HOUR = 0.004;
const GIB_HOUR = 0.00225;
const HOURS_A_MONTH = 730;

/** The provider sandbox of the selected workspace. */
export const orbsProvider = (state: AppState) => state.sandboxes.find((s) => s.role === "ampOrbProvider");

/** The orb sandboxes of the selected workspace. */
export const orbSandboxes = (state: AppState) => state.sandboxes.filter((s) => s.role === "ampOrb");

/** Amp's page of the thread an orb runs. Amp names the orb `amp-` and the thread's UUID. */
export function threadUrl(name: string): string | null {
  const m = /^amp-([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/.exec(name);
  return m ? `${AMP_URL}/threads/T-${m[1]}` : null;
}

/** vCPUs and GB of a size label such as "2 vCPU / 4 GB". */
function parseSize(label: string): { vcpus: number; gb: number } | null {
  const m = /^(\d+) vCPU \/ ([\d.]+) GB$/.exec(label);
  return m ? { vcpus: Number(m[1]), gb: Number(m[2]) } : null;
}

const hourly = (s: { vcpus: number; gb: number }) => s.vcpus * VCPU_HOUR + s.gb * GIB_HOUR;

/** "about $12 a month" for a sandbox of `label` that runs all the time. */
export function monthlyCost(label: string): string | null {
  const s = parseSize(label);
  return s ? `about $${Math.round(hourly(s) * HOURS_A_MONTH)} a month` : null;
}

/** "$0.034 an hour" while a sandbox of `label` runs. */
export function hourlyCost(label: string): string | null {
  const s = parseSize(label);
  return s ? `$${hourly(s).toFixed(3)} an hour` : null;
}

/** Signed in to Amp, the provider token saved and the provider service running. */
export const isConnected = (s: ProviderStatus | null | undefined) => !!s && s.signedIn && s.tokenSaved && s.service === "active";

function readDismissed(): boolean {
  try {
    return localStorage.getItem(CARD_DISMISSED) === "1";
  } catch {
    return false;
  }
}

function saveDismissed() {
  try {
    localStorage.setItem(CARD_DISMISSED, "1");
  } catch {
    // Only a convenience: the card shows again next time.
  }
}

function OrbMark() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" aria-hidden="true">
      <circle cx="12" cy="12" r="4" />
      <ellipse cx="12" cy="12" rx="10" ry="4.5" transform="rotate(-25 12 12)" />
    </svg>
  );
}

/** The list's offer to set Amp orbs up: in Amp mode, while the workspace has no provider. */
export function OrbsCard({ state, mode, onOrbs }: { state: AppState; mode: Mode; onOrbs: () => void }) {
  const [dismissed, setDismissed] = useState(readDismissed);
  if (mode !== "amp" || dismissed || orbsProvider(state)) return null;
  return (
    <section className="orbs-card" aria-label="Amp orbs">
      <div className="orbs-card-title">
        <OrbMark />
        <span>Run Amp threads on instabox</span>
      </div>
      <p>Amp orbs give each Amp thread its own sandbox here. They keep working while your computer sleeps.</p>
      <div className="row-buttons">
        <button
          className="btn sm"
          onClick={() => {
            saveDismissed();
            setDismissed(true);
          }}
        >
          Later
        </button>
        <button className="btn primary sm" onClick={onOrbs}>
          Set up Amp orbs
        </button>
      </div>
    </section>
  );
}

/** The line of a row of an Amp orbs sandbox, in place of its ADEs. */
export function RoleLine({ s, onOrbs }: { s: SandboxView; onOrbs: () => void }) {
  if (s.role === "ampOrbProvider") {
    return (
      <div className="machine-ade-row">
        <div className="machine-ade-summary">
          <span className="role-chip">Amp orbs provider</span>
          <span className="machine-ade-status">always on</span>
        </div>
        <button className="btn sm" onClick={onOrbs}>
          Status
        </button>
      </div>
    );
  }
  const url = threadUrl(s.name);
  return (
    <div className="machine-ade-row">
      <div className="machine-ade-summary">
        <span className="role-chip orb">Amp orb</span>
        <span className="machine-ade-status">{s.state === "running" ? "working on a thread" : s.state === "paused" ? "paused by Amp" : stateLabel(s.state).toLowerCase()}</span>
      </div>
      {url && (
        <button className="btn sm" onClick={() => openExternal(url)}>
          Open thread
        </button>
      )}
    </div>
  );
}

/** The details of an Amp orbs sandbox: Amp runs it, so it has no ADE, power or delete. */
export function OrbSandboxDetails({ sandbox: s, run, onOrbs }: { sandbox: SandboxView; run: Run; onOrbs: () => void }) {
  const provider = s.role === "ampOrbProvider";
  const url = provider ? null : threadUrl(s.name);
  return (
    <div className="scroll">
      <div className="stack">
        <section className="section">
          <div className="group">
            <div className="group-row orbs-note">
              <div className="fact">
                <span>{provider ? "The Amp orbs provider" : "Amp manages this sandbox"}</span>
                <span className="small muted">
                  {provider
                    ? "It runs all the time and starts a sandbox for each Amp thread. Change it on the Amp orbs page."
                    : "Amp starts, pauses and deletes it with its thread. Delete the thread in Amp to delete it."}
                </span>
              </div>
            </div>
          </div>
          {provider ? (
            <button className="btn primary lg" onClick={onOrbs}>
              Amp orbs status
            </button>
          ) : (
            url && (
              <button className="btn primary lg" onClick={() => openExternal(url)}>
                Open thread in Amp
              </button>
            )
          )}
        </section>
        <section className="section">
          <h2 className="section-label">Power</h2>
          <div className="group">
            <div className="group-row power-status">
              <span>Status</span>
              <span className="power-status-label">
                <StateDot state={s.state} />
                <span>{stateLabel(s.state)}</span>
              </span>
            </div>
            <div className="group-row">
              <span>Auto sleep</span>
              <span className="small muted">{provider ? "Never" : "Amp decides"}</span>
            </div>
            <div className="group-row">
              <span>Size</span>
              <span className="small muted">{s.size}</span>
            </div>
          </div>
        </section>
        <section className="section">
          <h2 className="section-label">Look inside</h2>
          <div className="group">
            <div className="group-row">
              <span>Terminal</span>
              <button className="btn sm" disabled={s.state !== "running"} onClick={() => run(() => openSsh(s.id))}>
                <Terminal />
                Open
              </button>
            </div>
          </div>
        </section>
      </div>
    </div>
  );
}

type StepState = "done" | "now" | "todo" | "failed";

function StepIcon({ state }: { state: StepState }) {
  if (state === "done")
    return (
      <span className="orbs-step-icon done" role="img" aria-label="Done">
        <Check />
      </span>
    );
  if (state === "now")
    return (
      <span className="orbs-step-icon now" role="img" aria-label="In progress">
        <Spinner />
      </span>
    );
  return <span className={`orbs-step-icon ${state}`} role="img" aria-label={state === "failed" ? "Failed" : "Not started"} />;
}

interface Step {
  title: string;
  detail: string;
  state: StepState;
  action?: { label: string; onClick: () => void };
}

function Steps({ steps }: { steps: Step[] }) {
  return (
    <ol className="group orbs-steps" aria-label="Setup steps">
      {steps.map((s) => (
        <li key={s.title} className={`orbs-step ${s.state}`}>
          <StepIcon state={s.state} />
          <div className="fact">
            <span className="orbs-step-title">{s.title}</span>
            <span className={`small ${s.state === "failed" ? "red" : "muted"}`}>{s.detail}</span>
            {s.action && (
              <button className="btn primary sm orbs-step-action" onClick={s.action.onClick}>
                {s.action.label}
              </button>
            )}
          </div>
        </li>
      ))}
    </ol>
  );
}

function imageText(status: ProviderStatus | null): string {
  switch (status?.image.status) {
    case "ready":
      return status.image.finishedAt && new Date(status.image.finishedAt).toDateString() === new Date().toDateString() ? "Updated today" : "Ready";
    case "building":
      return "Building, about 5 minutes";
    case "failed":
      return "Failed";
    default:
      return "Not built yet";
  }
}

function keyText(status: ProviderStatus | null): string {
  if (!status?.keyExpires) return "Unknown";
  const days = (new Date(status.keyExpires).getTime() - Date.now()) / 86_400_000;
  return days > 30 ? "Renews by itself" : "Renews soon";
}

/** Amp orbs on a plan that cannot run them. */
function PaidOnly() {
  return (
    <div className="stack">
      <div className="orbs-head">
        <span className="orbs-head-title">Amp orbs need a paid plan</span>
        <span className="small muted">The provider sandbox runs all the time. The Free plan pauses every sandbox after 30 minutes.</span>
      </div>
      <button className="btn primary lg" onClick={() => openExternal(PRICING_URL)}>
        See plans
      </button>
      <p className="small muted">You can still use Amp: install it on any sandbox and run it in a terminal.</p>
    </div>
  );
}

/** The Amp orbs page: setup, its status, and removal. */
export default function AmpOrbs({ state, run }: { state: AppState; run: Run }) {
  const provider = orbsProvider(state);
  const orbs = orbSandboxes(state);
  const { step } = state.orbs;
  const { accountId } = state;
  const status = provider && state.orbs.providerId === provider.id ? state.orbs.status : null;
  const connected = isConnected(status);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const providerId = provider?.id;
  const providerRunning = provider?.state === "running";
  const settled = connected && status?.image.status !== "building";

  // Read the provider's status now, and again every 10 s until it is connected and its image built.
  useEffect(() => {
    if (!providerId || step) return;
    void orbsRefresh(accountId).catch(() => {});
    if (settled) return;
    const t = setInterval(() => void orbsRefresh(accountId).catch(() => {}), 10_000);
    return () => clearInterval(t);
  }, [accountId, providerId, providerRunning, step, settled]);

  if (!state.orbs.allowed && !provider) return <div className="scroll orbs-view"><PaidOnly /></div>;

  const smallest = state.sizes[0]?.label ?? "";
  const providerSize = provider?.size ?? smallest;
  const orbSize = state.sizes.find((z) => z.vcpus === 4 && z.memMiB === 8192)?.label ?? smallest;
  const setUp = () => void run(() => orbsSetUp(accountId));
  const signIn = () => void run(() => orbsSignIn(accountId));

  const remove = (
    <div className="orbs-remove">
      <button className="btn text red" disabled={!!step} onClick={() => (confirmRemove ? void run(() => orbsRemove(accountId)) : setConfirmRemove(true))}>
        {confirmRemove ? "Confirm remove" : "Remove Amp orbs"}
      </button>
      <span className="small muted">Delete the threads in Amp first, so Amp deletes their sandboxes too.</span>
    </div>
  );

  if (provider && connected && !step) {
    return (
      <div className="scroll orbs-view">
        <div className="stack">
          <div className="orbs-head">
            <span className="orbs-head-title">
              <span className="dot running" aria-hidden="true" />
              Connected to Amp
            </span>
            <span className="small muted">instabox is your orb provider in Amp. Threads keep running when your computer sleeps.</span>
          </div>
          {!providerRunning && <Line tone="amber" text="The provider sandbox is not running, so Amp cannot start orbs."><button className="btn sm" onClick={setUp}>Repair</button></Line>}
          <section className="section">
            <h2 className="section-label">Provider</h2>
            <div className="group">
              <div className="group-row">
                <span>{provider.name}</span>
                <span className="power-status-label">
                  <StateDot state={provider.state} />
                  <span>{stateLabel(provider.state)}</span>
                </span>
              </div>
              <div className="group-row">
                <span>Size</span>
                <span className="small muted">{provider.size}</span>
              </div>
              <div className="group-row">
                <span>Auto sleep</span>
                <span className="small muted">{["Never", monthlyCost(provider.size)].filter(Boolean).join(" · ")}</span>
              </div>
            </div>
          </section>
          <section className="section">
            <h2 className="section-label">Orbs</h2>
            <div className="group">
              <div className="group-row">
                <span>Sandboxes</span>
                <span className="small muted">{orbs.length ? orbCounts(orbs) : "None yet"}</span>
              </div>
              <div className="group-row">
                <span>Orb image</span>
                <span className={`small ${status?.image.status === "failed" ? "red" : "muted"}`}>{imageText(status)}</span>
              </div>
              <div className="group-row">
                <span>instabox key</span>
                <span className="small muted">{keyText(status)}</span>
              </div>
            </div>
            {status?.image.status === "failed" && status.image.error && <p className="small red">{status.image.error}</p>}
          </section>
          <div className="row-buttons orbs-actions">
            <button className="btn primary" onClick={() => openExternal(AMP_URL)}>
              Open Amp
            </button>
            <button className="btn" disabled={status?.image.status === "building"} onClick={() => void run(() => orbsRebuildImage(accountId))}>
              Rebuild image
            </button>
          </div>
          {remove}
        </div>
      </div>
    );
  }

  const imageState: StepState =
    status?.image.status === "ready" ? "done" : status?.image.status === "building" ? "now" : status?.image.status === "failed" ? "failed" : "todo";
  const steps: Step[] = [
    { title: "Paid plan", detail: `${cap(state.tier)} · always-on sandboxes are allowed`, state: "done" },
    {
      title: "Provider sandbox",
      detail: [PROVIDER_NAME, providerSize, "always on"].filter(Boolean).join(" · "),
      state: step === "creating" || step === "installing" ? "now" : provider ? (providerRunning ? "done" : "failed") : "todo",
    },
    {
      title: "Sign in to Amp",
      detail: status?.signedIn ? "Signed in" : "A terminal opens on the provider. Follow it to sign in to Amp in your browser.",
      state: status?.signedIn ? "done" : status ? "now" : "todo",
      action: status && !status.tokenSaved && !step ? { label: "Open sign-in terminal", onClick: signIn } : undefined,
    },
    {
      title: "Add instabox to Amp",
      detail: "Made for you and set as your default orb provider. No token to copy.",
      state: status?.tokenSaved ? "done" : "todo",
    },
    {
      title: "Build the orb image",
      detail: status?.image.status === "failed" ? (status.image.error ?? "The image did not build") : "About 5 minutes. It updates every day.",
      state: imageState,
      action: status?.image.status === "failed" && !step ? { label: "Build again", onClick: () => void run(() => orbsRebuildImage(accountId)) } : undefined,
    },
    { title: "Connect to Amp", detail: "Then pick instabox for a thread in Amp.", state: connected ? "done" : "todo" },
  ];
  const stepLabel = step === "creating" ? "Creating the provider sandbox…" : step === "installing" ? "Installing on the provider…" : step === "removing" ? "Removing Amp orbs…" : null;

  return (
    <div className="scroll orbs-view">
      <div className="stack">
        <p className="orbs-intro">InstaADE adds one always-on sandbox to your workspace. It starts a sandbox for each Amp thread, and pauses it when Amp says so.</p>
        {provider && !providerRunning && !step && <Line tone="amber" text="The provider sandbox is not running."><button className="btn sm" onClick={setUp}>Repair</button></Line>}
        <Steps steps={steps} />
        <div className="orbs-cost">
          <span className="orbs-cost-title">What it costs</span>
          <span className="small muted">
            {`The provider sandbox runs all the time: ${monthlyCost(providerSize) ?? "a small sandbox"}. Each orb bills like a sandbox, so a ${orbSize} orb is ${hourlyCost(orbSize) ?? "billed"} while it runs.`}
          </span>
        </div>
        {stepLabel ? (
          <button className="btn primary lg" disabled>
            <Spinner />
            {stepLabel}
          </button>
        ) : !provider ? (
          <button className="btn primary lg" onClick={setUp}>
            Set up Amp orbs
          </button>
        ) : (
          <div className="row-buttons orbs-actions">
            <button className="btn" onClick={() => void orbsRefresh(accountId).catch(() => {})}>
              Check again
            </button>
            <button className="btn" onClick={setUp}>
              Repair
            </button>
          </div>
        )}
        {provider && !step && remove}
      </div>
    </div>
  );
}
