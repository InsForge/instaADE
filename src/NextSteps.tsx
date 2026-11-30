import { useState } from "react";
import { dismissNextStep, toErrorView } from "./api";
import AdeLogo from "./AdeLogo";
import { adeName } from "./ades";
import { copyText } from "./common";
import type { Run } from "./common";
import { Check, Copy } from "./icons";
import type { AdeId, AppState, NextStepView } from "./types";

/** What a next step says. `copy` is text the user types in the ADE, with its button's label.
 * `done`: how many steps, from the first, the ADE's app reports done while InstaADE follows the
 * step; null when it does not. */
export interface StepText {
  title: string;
  steps: string[];
  note: string | null;
  copy: { label: string; text: string } | null;
  done: number | null;
}

/** Orca's steps done by what it says: it lists the host after Sync (steps 1 and 2), has an SSH
 * connection to it after Connect (step 3), and a project ready on it once one is added (step 4). */
const ORCA_DONE = { notListed: 0, listed: 2, connected: 3, ready: 4 };

/** Every step of a followed next step is done: the block turns green, until Done. */
export const allDone = (text: StepText) => text.done !== null && text.done >= text.steps.length;

/** The words of each ADE's next step, from the facts the back end sends, in the apps' own
 * labels. `connect` names the button on this screen that sets the ADE up again. */
const TEXT: Partial<Record<AdeId, (step: NextStepView, connect: string) => StepText>> = {
  orca: ({ alias, seen }) => ({
    title: `Connect ${alias} in Orca`,
    steps: [
      "Open Settings → SSH Hosts",
      // An Orca that answers is a recent one, whose button says Sync.
      seen ? "Click Sync ~/.ssh/config" : "Click Sync ~/.ssh/config (Import in older Orca)",
      `Click Connect on ${alias}`,
      "Add project → /data/home",
    ],
    // Connected: SSH is up, and the project is the one thing left.
    note:
      seen === "ready"
        ? "Orca is ready. Open an agent in the project and send a prompt."
        : seen === "connected"
          ? "SSH connected. Now add /data/home as a project."
          : "Not listed? Use … → Restore removed hosts",
    copy: alias && seen !== "ready" ? { label: "Copy host name", text: alias } : null,
    done: seen ? ORCA_DONE[seen] : null,
  }),
  paseo: ({ alias, address }) => ({
    title: `Add ${alias} in Paseo`,
    steps: ["Open Settings → Switch host → Add host → Remote SSH", `Enter ${address} and click Connect`],
    note: null,
    copy: address ? { label: "Copy address", text: address } : null,
    done: null,
  }),
  // The SSH address holds a token, so the UI never shows it or copies it.
  paradev: (_, connect) => ({
    title: "Set up the host in Paradev",
    steps: ["Click Set up a host over SSH", "Paste the copied address (cleared after 1 min)", `Click ${connect} here again`],
    note: `Clipboard empty? Click ${connect} again.`,
    copy: null,
    done: null,
  }),
};

export const stepText = (step: NextStepView, connect = "Connect"): StepText | null => TEXT[step.ade]?.(step, connect) ?? null;

/** Finds a step's block on the screen, such as to scroll a new one into view. */
export const stepKey = (step: NextStepView) => `${step.sandboxId}:${step.ade}`;

/** Steps InstaADE follows: a tick on each one done, a pulsing dot on the one the user is on,
 * the number on the later ones. Nothing else says that InstaADE follows. */
function FollowedSteps({ steps, done }: { steps: string[]; done: number }) {
  return (
    <ol className="dialog-steps followed">
      {steps.map((s, i) => {
        const at = i < done ? "done" : i === done ? "current" : "later";
        return (
          <li key={s} className={at} aria-current={at === "current" ? "step" : undefined} aria-label={at === "done" ? `Done: ${s}` : undefined}>
            <span className="next-step-marker" aria-hidden="true">
              {at === "done" ? <Check /> : at === "current" ? <span className="next-step-dot" /> : `${i + 1}.`}
            </span>
            <span>{s}</span>
          </li>
        );
      })}
    </ol>
  );
}

function NextStep({ step, text, run }: { step: NextStepView; text: StepText; run: Run }) {
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const copy = (value: string) => {
    setError(null);
    copyText(Promise.resolve(value)).then(
      () => setCopied(true),
      (e) => {
        setCopied(false);
        setError(toErrorView(e).message);
      },
    );
  };
  return (
    <section className={`warn-card next-step${allDone(text) ? " ok-card" : ""}`} aria-label={text.title} data-next-step={stepKey(step)}>
      <div className="warn-head">
        <AdeLogo ade={step.ade} decorative />
        <h3 className="next-step-title strong">{text.title}</h3>
      </div>
      {text.done === null ? (
        <ol className="dialog-steps">
          {text.steps.map((s) => (
            <li key={s}>{s}</li>
          ))}
        </ol>
      ) : (
        <FollowedSteps steps={text.steps} done={text.done} />
      )}
      {text.note && <p className="small muted">{text.note}</p>}
      {error && (
        <p className="small red" role="alert">
          {error}
        </p>
      )}
      <div className="warn-buttons">
        {text.copy && (
          // "Copy" alone keeps the block's buttons on one row; the label names what it copies.
          <button className="btn sm" title={text.copy.text} aria-label={copied ? "Copied" : text.copy.label} onClick={() => copy(text.copy!.text)}>
            {copied ? <Check /> : <Copy />}
            {copied ? "Copied" : "Copy"}
          </button>
        )}
        <button className="btn sm primary" onClick={() => void run(() => dismissNextStep(step.sandboxId, step.ade))}>
          Done
        </button>
      </div>
    </section>
  );
}

/** What the user does next in an ADE's app for sandbox `id`, one block per ADE, until Done.
 * `connect`: the ADE that this screen's Connect button sets up (the row's); its step names
 * that button. Every other step names Install and its ADE, as the menu and the details do. */
export default function NextSteps({ state, id, run, connect }: { state: AppState; id: string; run: Run; connect?: AdeId }) {
  const steps = state.nextSteps.flatMap((step) => {
    const label = step.ade === connect ? "Connect" : `Install ${adeName(state, step.ade)}`;
    const text = step.sandboxId === id ? stepText(step, label) : null;
    return text ? [{ step, text }] : [];
  });
  if (!steps.length) return null;
  return (
    <div className="next-steps">
      {steps.map(({ step, text }) => (
        <NextStep key={step.ade} step={step} text={text} run={run} />
      ))}
    </div>
  );
}
