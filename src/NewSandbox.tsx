import { useId, useState } from "react";
import type { FormEvent } from "react";
import type { createSandbox } from "./api";
import { adeName, inTerminal, terminalApp } from "./ades";
import type { Mode } from "./ades";
import { PRICING_URL } from "./AmpOrbs";
import { openExternal, thisComputer } from "./common";
import type { Run } from "./common";
import { SystemMark } from "./icons";
import { runsOn, usd } from "./mac";
import type { System } from "./mac";
import NewMacFields, { EMPTY_MAC, resolveMac } from "./NewMacFields";
import Progress from "./Progress";
import type { AdeId, AppState, SandboxView, SleepChoice } from "./types";

export type CreateArgs = Parameters<typeof createSandbox>[0];

/** The server's default idle time (30 min), else the first choice that sleeps at all. */
export function defaultSleep(choices: SleepChoice[]): number {
  if (choices.some((c) => c.seconds === 1800)) return 1800;
  return choices.find((c) => c.seconds !== 0)?.seconds ?? 1800;
}

/** The name an empty Name field creates, shown in it in grey: dev-1, dev-2 and so on (mac-1 for
 * a Mac, win-1 for Windows, gpu-1 with a GPU), the first that no sandbox in the list has (upper or lower case). */
export function suggestedName(sandboxes: SandboxView[], prefix = "dev"): string {
  const taken = new Set(sandboxes.map((s) => s.name.toLowerCase()));
  let n = 1;
  while (taken.has(`${prefix}-${n}`)) n++;
  return `${prefix}-${n}`;
}

const FREE_SIZE = "4 vCPU / 8 GB";

const SYSTEMS: Record<System, string> = { linux: "Linux", gpu: "GPU", windows: "Windows", mac: "macOS" };
/** Several sandboxes of a system that is not plain Linux. */
const PLURAL = { gpu: "GPU sandboxes", windows: "Windows", mac: "Macs" };

/** What the create sets up, by mode and system. */
function setupText(state: AppState, mode: Mode, system: System): string | null {
  if (mode === "instabox") return null;
  if (system !== "linux" && !runsOn(system, mode)) {
    return `${adeName(state, mode)} does not work with ${PLURAL[system]} yet. You can use this one over SSH, or pick T3 Code in the switcher first.`;
  }
  if (mode === "t3") {
    return `Installs T3${state.t3 ? ` ${state.t3}` : ""}, the same version as T3 Code on ${thisComputer()}. Then the ${system === "mac" ? "new Mac" : "sandbox"} opens in T3 Code.`;
  }
  const name = adeName(state, mode);
  if (mode === "paradev") return `Sets the new sandbox up as a host with ${name}'s CLI, then opens a session on it. Without a signed-in CLI, you set it up in ${name}.`;
  if (mode === "paseo") return `Installs the ${name} daemon on the sandbox and opens ${name}, where you add the sandbox once.`;
  if (mode === "rex") return `Installs the ${name} server on the sandbox and opens ${name}, where you add the sandbox once.`;
  if (inTerminal(mode)) {
    // Herdr opens in Herdr Desktop when it is here.
    const app = terminalApp(state, mode);
    return `Installs ${name} on the sandbox. Then it opens in ${app ? app.name : `a terminal on ${thisComputer()}`}.`;
  }
  return `Sets the sandbox up for ${name}. Then it opens in ${name}.`;
}

interface Props {
  state: AppState;
  run: Run;
  /** The ADE the create sets up; plain Instabox sets none up. */
  mode: Mode;
  onConnect: (id: string, ade: AdeId) => void;
  /** Starts the create; the app returns to the list. */
  onCreate: (args: CreateArgs, sizeLabel: string) => void;
  onBack: () => void;
}

const cols = (n: number) => ({ gridTemplateColumns: `repeat(${n <= 3 ? Math.max(n, 1) : 2}, minmax(0, 1fr))` });

export default function NewSandbox({ state, run, mode, onConnect, onCreate, onBack }: Props) {
  const systemId = useId();
  const [picked, setPicked] = useState<System>("linux");
  const [macForm, setMacForm] = useState(EMPTY_MAC);
  // The offer of the system, once the user picks it.
  const offer = picked === "mac" ? state.mac : null;
  const windows = picked === "windows" ? state.windows : null;
  const gpus = picked === "gpu" ? state.gpu : null;
  const system: System = offer ? "mac" : windows ? "windows" : gpus ? "gpu" : "linux";
  const needsPro = (offer ?? windows ?? gpus)?.allowed === false;
  // Windows and GPU sandboxes have their own sizes and snapshots. The rest of the form is the
  // Linux one.
  const { snapshots } = gpus ?? windows ?? state;
  const info = needsPro ? null : setupText(state, mode, system);
  const free = state.tier === "free";
  const fromId = useId();
  const sizeId = useId();
  const [name, setName] = useState("");
  const [fromSnapshot, setFromSnapshot] = useState(false);
  // What the user picked. Until then (or once it leaves the list) the default applies:
  // the first ready snapshot, the plan's first size, the default auto sleep.
  const [pickedSnapshot, setPickedSnapshot] = useState("");
  const [pickedSize, setPickedSize] = useState("");
  const [pickedGpu, setPickedGpu] = useState("");
  const [pickedSleep, setPickedSleep] = useState<number | null>(null);

  const snapshot = fromSnapshot ? (snapshots.find((s) => s.id === pickedSnapshot) ?? snapshots[0]) : undefined;
  // A snapshot keeps its GPU type, and starts from the count and the size it was saved with.
  const saved = gpus?.snapshots.find((s) => s.id === snapshot?.id);
  const type = (gpu: string) => gpu.split(":")[0];
  const choices = (gpus?.choices ?? []).filter((c) => !saved || type(c.gpu) === type(saved.gpu));
  const choice = choices.find((c) => c.gpu === pickedGpu) ?? choices.find((c) => c.gpu === saved?.gpu) ?? choices[0];
  const sizes = gpus ? (choice?.sizes ?? []) : snapshot?.onlySize ? [snapshot.onlySize] : (windows ?? state).sizes;
  const size = sizes.find((z) => z.label === pickedSize) ?? sizes.find((z) => z.label === saved?.size) ?? sizes[0];
  const unpickGpu = () => {
    if (!gpus) return;
    setPickedGpu("");
    setPickedSize("");
  };
  const sleep =
    pickedSleep !== null && state.sleepChoices.some((c) => c.seconds === pickedSleep) ? pickedSleep : defaultSleep(state.sleepChoices);
  const systems = (["linux", "gpu", "windows", "mac"] as const).filter((os) => os === "linux" || state[os]);
  const working = state.progress !== null && state.progress.step !== "done" && !state.progress.error;
  // A failed create left a sandbox: offer only Retry on it (or Dismiss), not a second one.
  const failedWithSandbox = !!state.progress?.machineId && !!state.progress.error;
  // An empty field creates the name it shows in grey. A field of spaces shows none, so it creates none.
  const suggested = suggestedName(state.sandboxes, { linux: "dev", gpu: "gpu", windows: "win", mac: "mac" }[system]);
  const newName = name === "" ? suggested : name.trim();
  const canCreate =
    newName !== "" &&
    !needsPro &&
    !working &&
    !failedWithSandbox &&
    (offer ? resolveMac(offer, macForm).ready : (free || size !== undefined) && (!fromSnapshot || !!snapshot));

  const ade = mode !== "instabox" && runsOn(system, mode) ? mode : undefined;

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!canCreate) return;
    if (offer) {
      const { snapshot, size: macSize, mac } = resolveMac(offer, macForm);
      onCreate(
        {
          name: newName,
          snapshotId: snapshot?.id,
          vcpus: macSize.vcpus,
          memMiB: macSize.memMiB,
          ade,
          mac,
        },
        macSize.name,
      );
      return;
    }
    // The free plan fixes size and sleep, so the app sends the plan's values.
    onCreate(
      {
        name: newName,
        snapshotId: snapshot?.id,
        vcpus: free ? 4 : size.vcpus,
        memMiB: free ? 8192 : size.memMiB,
        autoSuspendAfterSeconds: free ? 1800 : sleep,
        ade,
        windows: !!windows || undefined,
        gpu: choice?.gpu,
      },
      free ? FREE_SIZE : size.label,
    );
  };

  return (
    <form className="view-form" onSubmit={submit}>
      <div className="scroll">
        <div className="stack">
          {systems.length > 1 && (
            <div className="field">
              <span id={systemId} className="section-label">
                System
              </span>
              <div className="seg" role="group" aria-labelledby={systemId} style={cols(systems.length)}>
                {systems.map((os) => (
                  <button
                    type="button"
                    key={os}
                    aria-pressed={os === system}
                    onClick={() => {
                      setPicked(os);
                      setFromSnapshot(false);
                    }}
                  >
                    <SystemMark system={os} />
                    {SYSTEMS[os]}
                  </button>
                ))}
              </div>
            </div>
          )}

          <div className="field">
            <label htmlFor="sb-name" className="section-label">
              Name
            </label>
            <input id="sb-name" className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder={suggested} autoComplete="off" />
          </div>

          {needsPro ? (
            <div className="info upgrade">
              <span className="strong">{offer ? "Macs need" : windows ? "Windows needs" : "GPUs need"} the Pro plan</span>
              <span className="small muted">Linux sandboxes work on your plan.</span>
              <button type="button" className="btn" onClick={() => openExternal(PRICING_URL)}>
                See plans
              </button>
            </div>
          ) : offer ? (
            <NewMacFields offer={offer} form={macForm} onChange={setMacForm} />
          ) : (
            <>
              <div className="field">
                <span id={fromId} className="section-label">
                  Start from
                </span>
                <div className="seg" role="group" aria-labelledby={fromId} style={cols(2)}>
                  <button type="button" aria-pressed={!fromSnapshot} onClick={() => setFromSnapshot(false)}>
                    {windows ? "Windows Server 2025" : gpus ? "Linux with CUDA" : "Standard Linux"}
                  </button>
                  <button type="button" aria-pressed={fromSnapshot} disabled={snapshots.length === 0} onClick={() => {
                    setFromSnapshot(true);
                    unpickGpu();
                  }}>
                    My snapshot
                  </button>
                </div>
                {fromSnapshot && (
                  <select aria-label="Snapshot" className="select wide" value={snapshot?.id ?? ""} onChange={(e) => {
                    setPickedSnapshot(e.target.value);
                    unpickGpu();
                  }}>
                    {snapshots.map((s) => (
                      <option key={s.id} value={s.id}>
                        {s.name}
                      </option>
                    ))}
                  </select>
                )}
              </div>

              {choice && (
                <div className="field">
                  <label htmlFor="sb-gpu" className="section-label">
                    GPU
                  </label>
                  <select id="sb-gpu" className="select wide" value={choice.gpu} onChange={(e) => {
                    setPickedGpu(e.target.value);
                    setPickedSize("");
                  }}>
                    {choices.map((c) => (
                      <option key={c.gpu} value={c.gpu}>
                        {c.name} · {usd(c.hourUsd)} an hour
                      </option>
                    ))}
                  </select>
                  <p className="small muted">
                    Paid while it runs, on top of vCPU and memory. If none is free, the sandbox waits in line for up to 24 hours at no cost.
                    {choice.stops && " It cannot pause: auto sleep stops it, which keeps its files but ends what runs."}
                  </p>
                </div>
              )}

              <div className="field">
                <span id={sizeId} className="section-label">
                  Size
                </span>
                <div className="seg" role="group" aria-labelledby={sizeId} style={cols(free ? 1 : windows && sizes.length > 1 ? 2 : sizes.length)}>
                  {free ? (
                    <button type="button" aria-pressed={true} disabled>
                      {FREE_SIZE}
                    </button>
                  ) : (
                    sizes.map((z) => (
                      <button type="button" key={z.label} aria-pressed={z.label === size?.label} onClick={() => setPickedSize(z.label)}>
                        {z.label}
                      </button>
                    ))
                  )}
                </div>
                {!!windows?.licenseVcpuHourUsd && size && (
                  <p className="small muted">
                    Windows license: {usd(windows.licenseVcpuHourUsd * size.vcpus)} an hour while it runs, on top of vCPU and memory.
                  </p>
                )}
              </div>

              <div className="field">
                <div className="inline-field">
                  <label htmlFor="sb-sleep" className="section-label">
                    Auto sleep
                  </label>
                  <select
                    id="sb-sleep"
                    className="select"
                    disabled={free}
                    value={free ? "free" : sleep}
                    onChange={(e) => setPickedSleep(Number(e.target.value))}
                  >
                    {free ? (
                      <option value="free">After 30 min</option>
                    ) : (
                      state.sleepChoices.map((s) => (
                        <option key={s.seconds} value={s.seconds}>
                          {s.label}
                        </option>
                      ))
                    )}
                  </select>
                </div>
              </div>
            </>
          )}

          {info && <p className="info">{info}</p>}

          {state.progress && (
            <div className="field">
              <h2 className="section-label">Setting up a sandbox</h2>
              <Progress state={state} run={run} mode={mode} onConnect={onConnect} />
            </div>
          )}
        </div>
      </div>
      <div className="foot actions">
        <button type="button" className="btn md" onClick={onBack}>
          Cancel
        </button>
        <button type="submit" className="btn md primary" disabled={!canCreate}>
          {offer ? "Create Mac" : "Create sandbox"}
        </button>
      </div>
    </form>
  );
}
