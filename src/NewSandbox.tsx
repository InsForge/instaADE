import { useId, useState } from "react";
import type { FormEvent } from "react";
import { type createSandbox, savePreset, toErrorView } from "./api";
import { adeName, inTerminal, terminalApp } from "./ades";
import type { Mode } from "./ades";
import { thisComputer } from "./common";
import type { Run } from "./common";
import Progress from "./Progress";
import type { AdeId, AppState, Preset, SandboxView, SleepChoice } from "./types";

export type CreateArgs = Parameters<typeof createSandbox>[0];

/** The server's default idle time (30 min), else the first choice that sleeps at all. */
export function defaultSleep(choices: SleepChoice[]): number {
  if (choices.some((c) => c.seconds === 1800)) return 1800;
  return choices.find((c) => c.seconds !== 0)?.seconds ?? 1800;
}

/** The name an empty Name field creates, shown in it in grey: dev-1, dev-2 and so on, the first
 * that no sandbox in the list has (upper or lower case). */
export function suggestedName(sandboxes: SandboxView[]): string {
  const taken = new Set(sandboxes.map((s) => s.name.toLowerCase()));
  let n = 1;
  while (taken.has(`dev-${n}`)) n++;
  return `dev-${n}`;
}

const FREE_SIZE = "4 vCPU / 8 GB";

/** What the create sets up, by mode. */
function setupText(state: AppState, mode: Mode): string | null {
  if (mode === "instabox") return null;
  if (mode === "t3") {
    return `Installs T3${state.t3 ? ` ${state.t3}` : ""}, the same version as T3 Code on ${thisComputer()}. Then the sandbox opens in T3 Code.`;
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
  const info = setupText(state, mode);
  const free = state.tier === "free";
  const fromId = useId();
  const sizeId = useId();
  const [presetId, setPresetId] = useState("");
  const [draft, setDraft] = useState<Preset | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState("");
  const [name, setName] = useState("");
  const [fromSnapshot, setFromSnapshot] = useState(false);
  // What the user picked. Until then (or once it leaves the list) the default applies:
  // the first ready snapshot, the plan's first size, the default auto sleep.
  const [pickedSnapshot, setPickedSnapshot] = useState("");
  const [pickedSize, setPickedSize] = useState("");
  const [pickedSleep, setPickedSleep] = useState<number | null>(null);

  const snapshotId = state.snapshots.some((s) => s.id === pickedSnapshot) ? pickedSnapshot : (state.snapshots[0]?.id ?? "");
  const size = state.sizes.find((z) => z.label === pickedSize) ?? state.sizes[0];
  const sleep =
    pickedSleep !== null && state.sleepChoices.some((c) => c.seconds === pickedSleep) ? pickedSleep : defaultSleep(state.sleepChoices);
  const working = state.progress !== null && state.progress.step !== "done" && !state.progress.error;
  // A failed create left a sandbox: offer only Retry on it (or Dismiss), not a second one.
  const failedWithSandbox = !!state.progress?.machineId && !!state.progress.error;
  // An empty field creates the name it shows in grey. A field of spaces shows none, so it creates none.
  const suggested = suggestedName(state.sandboxes);
  const newName = name === "" ? suggested : name.trim();
  const preset = state.presets.find((p) => p.id === presetId);
  const config: Omit<Preset, "id" | "name"> = draft ?? preset ?? {
    source: fromSnapshot ? { snapshotId } : "standard",
    vcpus: free ? 4 : size?.vcpus,
    memMiB: free ? 8192 : size?.memMiB,
    autoSuspendAfterSeconds: free ? 1800 : sleep,
  };
  const imageId = config.source === "standard" ? undefined : config.source.snapshotId;
  const image = state.snapshots.find((s) => s.id === imageId);
  const exactSize = state.sizes.find((s) => s.vcpus === config.vcpus && s.memMiB === config.memMiB);
  const interval = state.sleepChoices.find((c) => c.seconds === config.autoSuspendAfterSeconds);
  const unavailable = presetId && !preset ? "This preset is no longer available."
    : imageId !== undefined && !image ? `Snapshot ${imageId} is unavailable.`
    : free && (config.vcpus !== 4 || config.memMiB !== 8192 || config.autoSuspendAfterSeconds !== 1800) ? "This preset requires a paid plan."
    : !free && !exactSize ? "This size is unavailable."
    : !free && !interval ? "This auto sleep interval is unavailable."
    : null;
  const sizeLabel = free ? FREE_SIZE : exactSize?.label;
  const canCreate = newName !== "" && !working && !failedWithSandbox && !unavailable && !draft;

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (draft) {
      if (!state.presetScope || !draft.name.trim() || saving || unavailable) return;
      setSaving(true);
      setSaveError("");
      try {
        await savePreset(state.presetScope, { ...draft, name: draft.name.trim() });
        setDraft(null);
        setPresetId(draft.id);
      } catch (error) {
        setSaveError(toErrorView(error).message);
      } finally {
        setSaving(false);
      }
      return;
    }
    if (!canCreate || !sizeLabel) return;
    onCreate(
      {
        name: newName,
        snapshotId: imageId,
        vcpus: config.vcpus,
        memMiB: config.memMiB,
        autoSuspendAfterSeconds: config.autoSuspendAfterSeconds,
        ...(preset && state.presetScope && { presetId, presetScope: state.presetScope }),
        ade: mode === "instabox" ? undefined : mode,
      },
      sizeLabel,
    );
  };

  return (
    <form className="view-form" onSubmit={submit}>
      <div className="scroll">
        <div className="stack">
          <div className="field">
            <label htmlFor="sb-name" className="section-label">
              Name
            </label>
            <input id="sb-name" className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder={suggested} autoComplete="off" />
          </div>

          {state.presetScope && (
            <div className="field">
              {!draft ? (
                <div className="inline-field">
                  <label htmlFor="sb-preset" className="section-label">Preset</label>
                  <select id="sb-preset" className="select" value={presetId} onChange={(e) => setPresetId(e.target.value)}>
                    <option value="">Custom</option>
                    {presetId && !preset && <option value={presetId}>Unavailable</option>}
                    {state.presets.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
                  </select>
                  {!presetId && (
                    <button type="button" className="btn sm" disabled={!!unavailable} onClick={() => setDraft({ ...config, id: crypto.randomUUID(), name: "" })}>
                      Save preset
                    </button>
                  )}
                </div>
              ) : (
                <div className="inline-field">
                  <input className="input" style={{ minWidth: 0 }} aria-label="Preset name" placeholder="Preset name" autoFocus
                    value={draft.name} disabled={saving} onChange={(e) => setDraft({ ...draft, name: e.target.value })} />
                  <button type="submit" className="btn sm" disabled={saving || !draft.name.trim() || !!unavailable}>Save</button>
                  <button type="button" className="btn sm" disabled={saving} onClick={() => { setDraft(null); setSaveError(""); }}>Discard</button>
                </div>
              )}
              {saveError && <p role="alert" className="small red">{saveError}</p>}
              {(preset || draft) && (
                <p className="info" style={{ overflowWrap: "anywhere" }}>
                  {imageId === undefined ? "Standard Linux" : image?.name ?? imageId}
                  {" · "}{exactSize?.label ?? `${config.vcpus} vCPU / ${config.memMiB / 1024} GB`}
                  {" · Auto sleep: "}{interval?.label ?? `${config.autoSuspendAfterSeconds} s`}
                </p>
              )}
              {(presetId || draft) && unavailable && <p role="alert" className="small red">{unavailable}</p>}
            </div>
          )}

          {!presetId && !draft && (
            <>
              <div className="field">
                <span id={fromId} className="section-label">
                  Start from
                </span>
                <div className="seg" role="group" aria-labelledby={fromId} style={cols(2)}>
                  <button type="button" aria-pressed={!fromSnapshot} onClick={() => setFromSnapshot(false)}>
                    Standard Linux
                  </button>
                  <button type="button" aria-pressed={fromSnapshot} disabled={state.snapshots.length === 0} onClick={() => setFromSnapshot(true)}>
                    My snapshot
                  </button>
                </div>
                {fromSnapshot && (
                  <select aria-label="Snapshot" className="select wide" value={snapshotId} onChange={(e) => setPickedSnapshot(e.target.value)}>
                    {state.snapshots.map((s) => (
                      <option key={s.id} value={s.id}>
                        {s.name}
                      </option>
                    ))}
                  </select>
                )}
              </div>

              <div className="field">
                <span id={sizeId} className="section-label">
                  Size
                </span>
                <div className="seg" role="group" aria-labelledby={sizeId} style={cols(free ? 1 : state.sizes.length)}>
                  {free ? (
                    <button type="button" aria-pressed={true} disabled>
                      {FREE_SIZE}
                    </button>
                  ) : (
                    state.sizes.map((z) => (
                      <button type="button" key={z.label} aria-pressed={z.label === size?.label} onClick={() => setPickedSize(z.label)}>
                        {z.label}
                      </button>
                    ))
                  )}
                </div>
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
          Create sandbox
        </button>
      </div>
    </form>
  );
}
