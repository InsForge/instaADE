import { useState } from "react";
import { dismissNextStep, toErrorView } from "./api";
import AdeLogo from "./AdeLogo";
import { adeName, stepShows } from "./ades";
import type { Mode } from "./ades";
import { copyText } from "./common";
import type { Run } from "./common";
import FollowedSteps from "./FollowedSteps";
import { Check, Copy } from "./icons";
import ParadevRepoStep from "./ParadevRepoStep";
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

/** Paradev's steps: set the host up. Once its host runs, its one step is the block that signs
 * GitHub in and brings a repo (`ParadevRepoStep`), so that step has no text here. */
function paradevText(step: NextStepView, connect: string): StepText | null {
  if (step.kind === "addRepo") return null;
  // The SSH address holds a token, so the UI never shows it or copies it.
  return {
    title: "Set up the host in Paradev",
    steps: ["Click Set up a host over SSH", "Paste the copied address (cleared after 1 min)", `Click ${connect} here again`],
    note: `Clipboard empty? Click ${connect} again.`,
    copy: null,
    done: null,
  };
}

/** The words of each ADE's next step, from the facts the back end sends, in the apps' own
 * labels. `connect` names the button on this screen that sets the ADE up again. */
const TEXT: Partial<Record<AdeId, (step: NextStepView, connect: string) => StepText | null>> = {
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
    // Paseo 0.17.6 and later have Hosts in Settings. Older ones add a host from the host
    // picker, titled Switch host.
    steps: ["Open Settings → Hosts (Switch host in older Paseo) → Add host → Remote SSH", `Enter ${address} and click Connect`],
    note: null,
    copy: address ? { label: "Copy address", text: address } : null,
    done: null,
  }),
  // Rex 1.0 keeps its own list of remote hosts, so the user adds the sandbox there once. With
  // Remote Control on, Open shows the sandbox's session in Rex, or opens Add Remote Host… when
  // Rex does not list the sandbox yet.
  rex: ({ alias, address, kind }) => ({
    title: `Add ${alias} in Rex`,
    steps:
      kind === "addHostShown"
        ? [`Paste ${address} as the URL in Add Remote Host…`, "Click Add"]
        : ["Open Settings → Remote Hosts → Add Remote Host…", `Enter ${address} as the URL and click Add`],
    note: kind === "allowControl" ? "Turn on Remote Control in Rex's Settings → General, and Open in Rex goes straight to this sandbox's session." : null,
    copy: address ? { label: "Copy address", text: address } : null,
    done: null,
  }),
  // OpenCode 2 adds a remote server over SSH itself, as the host InstaADE writes, and finds
  // the server InstaADE runs there.
  opencode: ({ alias, address }) => ({
    title: `Add ${alias} in OpenCode`,
    steps: ["Open Settings → Servers → Add server → Add SSH server", `Enter ${address} and click Add server`],
    // Add server also takes a pairing link, which reaches the sandbox over HTTPS without SSH.
    note: "Or use Copy pairing link in the sandbox's menu, and paste the link in Add server.",
    copy: address ? { label: "Copy host name", text: address } : null,
    done: null,
  }),
  paradev: paradevText,
  // Herdr Desktop without herdr-core: it offers to install it, and InstaADE adds the sandbox
  // once it is there.
  herdr: ({ kind }) =>
    kind === "installCore"
      ? {
          title: "Install herdr-core in Herdr Desktop",
          steps: ["Install herdr-core when Herdr Desktop asks for it", "Click Open in Herdr here again"],
          note: null,
          copy: null,
          done: null,
        }
      : null,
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

/** Paradev's step that brings a repo, which InstaADE clones for the user (`ParadevRepoStep`). */
const bringsRepo = (step: NextStepView) => step.ade === "paradev" && step.kind === "addRepo";

/** What the user does next in an ADE's app for sandbox `id`, one block per ADE, until Done,
 * while `mode` shows it (`stepShows`).
 * `connect`: the ADE that this screen's Connect button sets up (the row's); its step names
 * that button. Every other step names Install and its ADE, as the menu and the details do.
 * `onChooseRepo`: opens the repo picker of a sandbox, for Paradev's repo step. */
export default function NextSteps({
  state,
  id,
  run,
  mode,
  connect,
  onChooseRepo,
}: {
  state: AppState;
  id: string;
  run: Run;
  mode: Mode;
  connect?: AdeId;
  onChooseRepo: (id: string) => void;
}) {
  const steps = state.nextSteps.flatMap((step): { step: NextStepView; text: StepText | null }[] => {
    if (step.sandboxId !== id || !stepShows(step, mode)) return [];
    if (bringsRepo(step)) return [{ step, text: null }];
    const label = step.ade === connect ? "Connect" : `Install ${adeName(state, step.ade)}`;
    const text = stepText(step, label);
    return text ? [{ step, text }] : [];
  });
  if (!steps.length) return null;
  return (
    <div className="next-steps">
      {steps.map(({ step, text }) =>
        text ? (
          <NextStep key={step.ade} step={step} text={text} run={run} />
        ) : (
          <ParadevRepoStep key={step.ade} state={state} step={step} run={run} stepKey={stepKey(step)} onChooseRepo={onChooseRepo} />
        ),
      )}
    </div>
  );
}
