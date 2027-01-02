import { useEffect, useId, useRef, useState } from "react";
import type { ReactNode } from "react";
import { clock, minimumEnd, sizeOf, usd, when } from "./mac";
import { Close } from "./icons";
import type { MacBilling, MacOffer, SandboxView } from "./types";

/** What the app asks before it stops, deletes or starts a Mac. */
export type MacAsk = "stop" | "delete" | "start";

interface Props {
  ask: MacAsk;
  sandbox: SandboxView;
  offer: MacOffer | null;
  /** now: at once, and not at the end of its 24-hour minimum. */
  onStop: (now: boolean) => void;
  onDelete: (now: boolean) => void;
  onStart: (billing: MacBilling) => void;
  onClose: () => void;
}

interface Choice<T extends string> {
  value: T;
  title: string;
  note?: string;
}

function Choices<T extends string>({ label, choices, value, onChange }: { label: string; choices: Choice<T>[]; value: T; onChange: (v: T) => void }) {
  const name = useId();
  return (
    <div className="options" role="radiogroup" aria-label={label}>
      {choices.map((c) => (
        <label key={c.value} className="option">
          <input type="radio" name={name} checked={c.value === value} onChange={() => onChange(c.value)} />
          <span>
            <span className="option-title">{c.title}</span>
            {c.note && <span className="small muted">{c.note}</span>}
          </span>
        </label>
      ))}
    </div>
  );
}

/**
 * Asks when a stop or delete inside a Mac's 24-hour minimum happens, since the minimum is paid
 * either way, and how a start is paid once that period is over.
 */
export default function MacDialog({ ask, sandbox: s, offer, onStop, onDelete, onStart, onClose }: Props) {
  const titleId = useId();
  const box = useRef<HTMLDivElement>(null);
  const [at, setAt] = useState<"end" | "now">("end");
  const [pick, setPick] = useState<MacBilling>("perMinute");

  useEffect(() => {
    const before = document.activeElement;
    // What is behind it takes no clicks and no Tab.
    const scrim = box.current?.parentElement;
    const behind = [...(scrim?.parentElement?.children ?? [])].filter((e) => e !== scrim && !e.hasAttribute("inert"));
    behind.forEach((e) => e.setAttribute("inert", ""));
    // Focusing scrolls the popover, which clips but still scrolls.
    box.current?.focus({ preventScroll: true });
    return () => {
      behind.forEach((e) => e.removeAttribute("inert"));
      if (before instanceof HTMLElement && before.isConnected) before.focus({ preventScroll: true });
    };
  }, []);
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      onClose();
    };
    document.addEventListener("keydown", key);
    return () => document.removeEventListener("keydown", key);
  }, [onClose]);

  const m = s.mac;
  if (!m) return null;

  let title: string;
  let body: ReactNode;
  let action: { label: string; danger?: boolean; off?: boolean; run: () => void };
  if (ask === "start") {
    const size = sizeOf(offer, m);
    const minimumOnly = size?.minuteUsd === null;
    const billing = minimumOnly ? "minimum" : pick;
    const perMinute: Choice<MacBilling> = {
      value: "perMinute",
      title: "Per minute",
      note: size?.minuteUsd ? `${usd(size.minuteUsd)} a minute, no minimum` : undefined,
    };
    title = `Start ${s.name}`;
    // Without its price, nothing starts that costs money.
    body = !size ? (
      <p className="soft">Its price is not available right now. Try again later.</p>
    ) : (
      <>
        <p className="soft">Its last 24-hour period is over. Choose how to pay for this start.</p>
        <Choices
          label="Billing"
          value={billing}
          onChange={setPick}
          choices={[
            ...(minimumOnly ? [] : [perMinute]),
            {
              value: "minimum",
              title: "24-hour minimum",
              note: `${usd(size.hourUsd)} an hour. You pay at least ${usd(size.minimumUsd)}, even if you stop it early.`,
            },
          ]}
        />
      </>
    );
    action = { label: "Start Mac", off: !size, run: () => onStart(billing) };
  } else {
    const stop = ask === "stop";
    const end = minimumEnd(s);
    const act = stop ? onStop : onDelete;
    const verb = stop ? "Stop" : "Delete";
    // A date by the end of the minimum (or minutes after, as the API sets it) leaves only the other
    // choice. A later one, set elsewhere, does not.
    const byEnd = (t: string | null) => (t && end && Date.parse(t) - Date.parse(end) <= 300_000 ? t : null);
    const set = byEnd(m.deletesAt) ?? (stop ? byEnd(m.stopsAt) : null);
    const now = !end || !!set || at === "now";
    title = `${verb} ${s.name}?`;
    body = (
      <>
        {set && <p className="soft">{`It already ${set === m.deletesAt ? "deletes" : "stops"} ${when(set)}.`}</p>}
        {end && !set && (
          <p className="soft">
            {`Its 24-hour minimum ends ${when(end)}. You pay ${m.hourUsd === null ? "the minimum" : `the ${usd(m.hourUsd * 24)}`} either way.`}
          </p>
        )}
        {end && !set ? (
          <Choices
            label={`When to ${verb.toLowerCase()} it`}
            value={at}
            onChange={setAt}
            choices={[
              { value: "end", title: `${verb} at ${clock(end)}`, note: "Keep using it for the time you paid for" },
              { value: "now", title: `${verb} now`, note: stop ? "Files stay. Running programs end." : "Its files are gone for good." },
            ]}
          />
        ) : (
          <p className="muted">{stop ? "Stop it now? Files stay, and running programs end." : "Delete it now? Its files are gone for good."}</p>
        )}
      </>
    );
    action = { label: now ? `${verb} now` : `Schedule ${verb.toLowerCase()}`, danger: !stop && now, run: () => act(now) };
  }

  return (
    <div className="dialog-scrim">
      <div ref={box} className="dialog" role="dialog" aria-modal="true" aria-labelledby={titleId} tabIndex={-1}>
        <div className="dialog-head">
          <h2 id={titleId} className="dialog-title">
            {title}
          </h2>
          <button className="icon-btn" aria-label="Close" onClick={onClose}>
            <Close />
          </button>
        </div>
        {body}
        <div className="dialog-foot">
          <button className="btn md" onClick={onClose}>
            Cancel
          </button>
          <button
            className={`btn md ${action.danger ? "danger" : "primary"}`}
            disabled={action.off}
            onClick={() => {
              onClose();
              action.run();
            }}
          >
            {action.label}
          </button>
        </div>
      </div>
    </div>
  );
}
