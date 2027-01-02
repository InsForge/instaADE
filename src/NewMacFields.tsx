import { useId, useState } from "react";
import type { ClipboardEvent, ReactNode } from "react";
import { PRICING_URL } from "./AmpOrbs";
import { openExternal } from "./common";
import { ChevronDown, ChevronRight, Close, Plus } from "./icons";
import { envError, envOf, parseEnv, usd } from "./mac";
import type { EnvRow } from "./mac";
import type { MacBilling, MacOffer, MacSize } from "./types";

/** What the form of a new Mac holds. NewSandbox keeps it, so a look at Linux loses nothing. */
export interface MacForm {
  fromSnapshot: boolean;
  snapshotId: string;
  size: string;
  billing: MacBilling;
  /** The minimum the user accepted, in USD. It does not accept another one. */
  acceptedUsd: number | null;
  env: EnvRow[];
}

export const EMPTY_MAC: MacForm = { fromSnapshot: false, snapshotId: "", size: "", billing: "perMinute", acceptedUsd: null, env: [] };

/** The form's picks, with what applies until the user picks or once a pick is gone. */
export function resolveMac(offer: MacOffer, form: MacForm) {
  const snapshot = form.fromSnapshot ? (offer.snapshots.find((s) => s.id === form.snapshotId) ?? offer.snapshots[0]) : undefined;
  const large = offer.sizes[offer.sizes.length - 1];
  // A Mac Large's snapshot does not fit on a smaller Mac.
  const size = snapshot?.largeOnly ? large : (offer.sizes.find((z) => z.name === form.size) ?? offer.sizes[0]);
  const billing: MacBilling = size?.minuteUsd === null ? "minimum" : form.billing;
  const accepted = !!size && form.acceptedUsd === size.minimumUsd;
  const error = envError(form.env);
  const ready = offer.allowed && !!size && (!form.fromSnapshot || !!snapshot) && (billing === "perMinute" || accepted) && !error;
  return { snapshot, size, billing, accepted, error, ready, mac: { billing, env: envOf(form.env) } };
}

const specs = (z: MacSize) => [`${z.vcpus} vCPU`, `${z.memMiB / 1024} GB`, z.diskGiB && `${z.diskGiB} GB`].filter(Boolean).join(" · ");

/** Two big choices side by side, each with a line under it. */
function Pair({ label, children }: { label: string; children: ReactNode }) {
  const id = useId();
  return (
    <div className="field">
      <span id={id} className="section-label">
        {label}
      </span>
      <div className="seg two" role="group" aria-labelledby={id}>
        {children}
      </div>
    </div>
  );
}

function EnvFields({ rows, error, onChange }: { rows: EnvRow[]; error: string | null; onChange: (rows: EnvRow[]) => void }) {
  const [open, setOpen] = useState(rows.length > 0);
  const id = useId();
  const set = (i: number, patch: Partial<EnvRow>) => onChange(rows.map((r, j) => (j === i ? { ...r, ...patch } : r)));
  // A .env file pasted into a name fills the rows, in place of the one it was pasted in.
  const paste = (i: number) => (e: ClipboardEvent<HTMLInputElement>) => {
    const pasted = parseEnv(e.clipboardData.getData("text"));
    if (!pasted.length) return;
    e.preventDefault();
    const names = new Set(pasted.map((r) => r.name));
    const last = pasted.filter((r, j) => !pasted.slice(j + 1).some((x) => x.name === r.name));
    const keep = (r: EnvRow) => !names.has(r.name) && (r.name !== "" || r.value !== "");
    onChange([...rows.slice(0, i).filter(keep), ...last, ...rows.slice(i + 1).filter(keep)]);
  };
  return (
    <div className="field">
      <button
        type="button"
        className="disclosure"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => {
          if (!open && rows.length === 0) onChange([{ name: "", value: "" }]);
          setOpen(!open);
        }}
      >
        {open ? <ChevronDown /> : <ChevronRight />}
        Environment variables
      </button>
      {open && (
        <div id={id} className="field">
          {rows.map((r, i) => (
            <div key={i} className="env-row">
              <input
                className="input"
                aria-label={`Name of variable ${i + 1}`}
                placeholder="NAME"
                value={r.name}
                autoComplete="off"
                autoCapitalize="off"
                autoCorrect="off"
                spellCheck={false}
                onChange={(e) => set(i, { name: e.target.value.trim() })}
                onPaste={paste(i)}
              />
              <input
                className="input"
                type="password"
                aria-label={`Value of variable ${i + 1}`}
                placeholder="Value"
                value={r.value}
                autoComplete="off"
                onChange={(e) => set(i, { value: e.target.value })}
              />
              <button type="button" className="icon-btn" aria-label={`Remove variable ${i + 1}`} onClick={() => onChange(rows.filter((_, j) => j !== i))}>
                <Close />
              </button>
            </div>
          ))}
          <div className="env-foot">
            <button type="button" className="btn" onClick={() => onChange([...rows, { name: "", value: "" }])}>
              <Plus />
              Add variable
            </button>
            <span className="small muted">Or paste a .env file into a name</span>
          </div>
        </div>
      )}
      {error && (
        <p className="small red" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/** The part of the New sandbox form that only a Mac has. */
export default function NewMacFields({ offer, form, onChange }: { offer: MacOffer; form: MacForm; onChange: (form: MacForm) => void }) {
  const fromId = useId();
  const { snapshot, size, billing, accepted, error } = resolveMac(offer, form);
  const set = (patch: Partial<MacForm>) => onChange({ ...form, ...patch });
  if (!offer.allowed) {
    return (
      <div className="info upgrade">
        <span className="strong">Macs need the Pro plan</span>
        <span className="small muted">Linux sandboxes work on your plan.</span>
        <button type="button" className="btn" onClick={() => openExternal(PRICING_URL)}>
          See plans
        </button>
      </div>
    );
  }
  return (
    <>
      <div className="field">
        <span id={fromId} className="section-label">
          Start from
        </span>
        <div className="seg halves" role="group" aria-labelledby={fromId}>
          <button type="button" aria-pressed={!form.fromSnapshot} onClick={() => set({ fromSnapshot: false })}>
            macOS 26 Tahoe
          </button>
          <button type="button" aria-pressed={form.fromSnapshot} disabled={offer.snapshots.length === 0} onClick={() => set({ fromSnapshot: true })}>
            My snapshot
          </button>
        </div>
        {snapshot && (
          <select aria-label="Snapshot" className="select wide" value={snapshot.id} onChange={(e) => set({ snapshotId: e.target.value })}>
            {offer.snapshots.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name}
              </option>
            ))}
          </select>
        )}
      </div>

      <Pair label="Size">
        {offer.sizes.map((z) => (
          <button
            type="button"
            key={z.name}
            aria-pressed={z.name === size?.name}
            disabled={!!snapshot?.largeOnly && z.name !== size?.name}
            onClick={() => set({ size: z.name })}
          >
            {z.name}
            <small>{specs(z)}</small>
          </button>
        ))}
      </Pair>
      {snapshot?.largeOnly && <p className="small muted">This snapshot is of a Mac Large, so it needs one.</p>}

      {size && (
        <Pair label="Billing">
          {size.minuteUsd !== null && (
            <button type="button" aria-pressed={billing === "perMinute"} onClick={() => set({ billing: "perMinute", acceptedUsd: null })}>
              Per minute
              <small>{usd(size.minuteUsd)} a minute</small>
            </button>
          )}
          <button type="button" aria-pressed={billing === "minimum"} onClick={() => set({ billing: "minimum" })}>
            {size.minimumHours}-hour minimum
            <small>{usd(size.hourUsd)} an hour</small>
          </button>
        </Pair>
      )}
      {size &&
        (billing === "perMinute" ? (
          <p className="small muted">No minimum. You pay while the Mac is running.</p>
        ) : (
          <label className="accept">
            <input type="checkbox" checked={accepted} onChange={(e) => set({ acceptedUsd: e.target.checked ? size.minimumUsd : null })} />
            <span>I accept the {usd(size.minimumUsd)} minimum, even if I stop or delete this Mac early.</span>
          </label>
        ))}

      <EnvFields rows={form.env} error={error} onChange={(env) => set({ env })} />
    </>
  );
}
