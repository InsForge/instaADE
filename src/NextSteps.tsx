import { useState } from "react";
import { dismissNextStep, toErrorView } from "./api";
import AdeLogo from "./AdeLogo";
import { adeName } from "./ades";
import { copyText } from "./common";
import type { Run } from "./common";
import FollowedSteps from "./FollowedSteps";
import { githubOf } from "./GitHubSignIn";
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

/** Where the user signs GitHub in on the step's sandbox, as far as the app knows. signedIn: it is.
 * below: the sign-in block under the step offers it. details: the sandbox's details do. missing:
 * the sandbox has no GitHub CLI. */
export type GitHubHint = "signedIn" | "below" | "details" | "missing";

/** `GitHubHint` for sandbox `id`, from what the app last checked. The block under the step shows
 * while a sign-in runs, and offers it on a running sandbox until Later. */
export function githubHint(state: AppState, id: string): GitHubHint {
  const g = githubOf(state, id);
  const running = state.sandboxes.some((s) => s.id === id && s.state === "running");
  switch (g?.status) {
    case "signedIn":
    case "missing":
      return g.status;
    case "starting":
    case "stopping":
    case "signing":
      return "below";
    case "signedOut":
      return running && !g.later ? "below" : "details";
    default:
      return "details";
  }
}

/** The step that signs GitHub in, in the labels of the block below or the details. */
const signIn = (hint: GitHubHint) => (hint === "below" ? "Click Sign in to GitHub below" : "In this sandbox's details, click Sign in under GitHub");

/** Paradev's steps: set the host up, or, once its host runs, give git a name and email so
 * Paradev can make the session. Bringing a repo is a block of its own (`ParadevRepoStep`), so it
 * has no text here. */
function paradevText(step: NextStepView, connect: string, github: GitHubHint): StepText | null {
  const plain = (title: string, steps: string[]): StepText => ({ title, steps, note: null, copy: null, done: null });
  const canSignIn = github === "below" || github === "details";
  if (step.kind === "addRepo") return null;
  if (step.kind === "gitIdentity") {
    const set = canSignIn ? `${signIn(github)}. It sets them.` : "Set git's user.name and user.email on the sandbox";
    return plain("Paradev needs git's name and email on the sandbox", [set, "Click Open in Paradev again"]);
  }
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
 * labels. `connect` names the button on this screen that sets the ADE up again. `github`: where
 * the user signs GitHub in on the step's sandbox. */
const TEXT: Partial<Record<AdeId, (step: NextStepView, connect: string, github: GitHubHint) => StepText | null>> = {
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

export const stepText = (step: NextStepView, connect = "Connect", github: GitHubHint = "details"): StepText | null =>
  TEXT[step.ade]?.(step, connect, github) ?? null;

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

/** What the user does next in an ADE's app for sandbox `id`, one block per ADE, until Done.
 * `connect`: the ADE that this screen's Connect button sets up (the row's); its step names
 * that button. Every other step names Install and its ADE, as the menu and the details do.
 * `onChooseRepo`: opens the repo picker of a sandbox, for Paradev's repo step. */
export default function NextSteps({
  state,
  id,
  run,
  connect,
  onChooseRepo,
}: {
  state: AppState;
  id: string;
  run: Run;
  connect?: AdeId;
  onChooseRepo: (id: string) => void;
}) {
  const steps = state.nextSteps.flatMap((step): { step: NextStepView; text: StepText | null }[] => {
    if (step.sandboxId !== id) return [];
    if (bringsRepo(step)) return [{ step, text: null }];
    const label = step.ade === connect ? "Connect" : `Install ${adeName(state, step.ade)}`;
    const text = stepText(step, label, githubHint(state, id));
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
