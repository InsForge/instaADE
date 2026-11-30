import { useState } from "react";
import { dismissNextStep, toErrorView } from "./api";
import AdeLogo from "./AdeLogo";
import { adeName } from "./ades";
import { copyText } from "./common";
import type { Run } from "./common";
import { Check, Copy } from "./icons";
import type { AdeId, AppState, NextStepView } from "./types";

/** What a next step says. `copy` is text the user types in the ADE, with its button's label. */
export interface StepText {
  title: string;
  steps: string[];
  note: string | null;
  copy: { label: string; text: string } | null;
}

/** The words of each ADE's next step, from the facts the back end sends, in the apps' own
 * labels. `connect` names the button on this screen that sets the ADE up again. */
const TEXT: Partial<Record<AdeId, (step: NextStepView, connect: string) => StepText>> = {
  orca: ({ alias }) => ({
    title: `Connect ${alias} in Orca`,
    steps: [
      "Open Settings → SSH Hosts",
      "Click Sync ~/.ssh/config (Import in older Orca)",
      `Click Connect on ${alias}`,
      "Add project → /data/home",
    ],
    note: "Not listed? Use … → Restore removed hosts",
    copy: alias ? { label: "Copy host name", text: alias } : null,
  }),
  paseo: ({ alias, address }) => ({
    title: `Add ${alias} in Paseo`,
    steps: ["Open Settings → Switch host → Add host → Remote SSH", `Enter ${address} and click Connect`],
    note: null,
    copy: address ? { label: "Copy address", text: address } : null,
  }),
  // The SSH address holds a token, so the UI never shows it or copies it.
  paradev: (_, connect) => ({
    title: "Set up the host in Paradev",
    steps: ["Click Set up a host over SSH", "Paste the copied address (cleared after 1 min)", `Click ${connect} here again`],
    note: `Clipboard empty? Click ${connect} again.`,
    copy: null,
  }),
};

export const stepText = (step: NextStepView, connect = "Connect"): StepText | null => TEXT[step.ade]?.(step, connect) ?? null;

/** Finds a step's block on the screen, such as to scroll a new one into view. */
export const stepKey = (step: NextStepView) => `${step.sandboxId}:${step.ade}`;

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
    <section className="warn-card next-step" aria-label={text.title} data-next-step={stepKey(step)}>
      <div className="warn-head">
        <AdeLogo ade={step.ade} decorative />
        <h3 className="next-step-title strong">{text.title}</h3>
      </div>
      <ol className="dialog-steps">
        {text.steps.map((s) => (
          <li key={s}>{s}</li>
        ))}
      </ol>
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
