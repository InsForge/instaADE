import { cancelRepo, dismissNextStep, githubSignIn } from "./api";
import AdeLogo from "./AdeLogo";
import type { Run } from "./common";
import FollowedSteps from "./FollowedSteps";
import { githubOf } from "./GitHubSignIn";
import { GitHubMark } from "./icons";
import type { AppState, NextStepView } from "./types";

const CHOOSE = "Choose the repo to work on";

function Head({ title }: { title: string }) {
  return (
    <div className="warn-head">
      <AdeLogo ade="paradev" decorative />
      <h3 className="next-step-title strong">{title}</h3>
    </div>
  );
}

/**
 * Paradev's step once the sandbox's session opened: bring a repo there. The user signs GitHub in
 * on the sandbox (the GitHub sign-in's own flow), then picks a repo in InstaADE's picker, which
 * Paradev's CLI clones on the sandbox and Paradev opens. While it clones, Cancel kills the CLI.
 * Once Paradev opened it, the block turns green until Done. Later and Done take it off as Done
 * on any next step does.
 */
export default function ParadevRepoStep({
  state,
  step,
  run,
  stepKey,
  onChooseRepo,
}: {
  state: AppState;
  step: NextStepView;
  run: Run;
  /** Finds the block on the screen (`NextSteps.stepKey`). */
  stepKey: string;
  onChooseRepo: (id: string) => void;
}) {
  const id = step.sandboxId;
  const name = state.sandboxes.find((s) => s.id === id)?.name ?? id;
  const g = githubOf(state, id);
  const signing = g?.status === "starting" || g?.status === "stopping" || g?.status === "signing";
  // Signed in: done. No GitHub CLI: there is nothing to sign in, and a public repo still clones.
  const github = g?.status === "signedIn" ? [g.login ? `Signed in to GitHub as ${g.login}` : "Signed in to GitHub"] : [];
  const canChoose = g?.status === "signedIn" || g?.status === "missing";
  const repo = step.repo;
  const dismiss = () => void run(() => dismissNextStep(id, "paradev"));

  if (repo?.status === "ready") {
    const title = `${repo.fullName.split("/")[1]} is ready in Paradev`;
    const steps = [...github, `Chose ${repo.fullName}`, `Cloned on ${name}`];
    return (
      <section className="warn-card ok-card next-step" aria-label={title} data-next-step={stepKey}>
        <Head title={title} />
        <FollowedSteps steps={steps} done={steps.length} />
        <p className="small muted">Paradev opened it on {name}. Write your first prompt there.</p>
        <div className="warn-buttons">
          <button className="btn sm" onClick={() => onChooseRepo(id)}>
            Choose another repo
          </button>
          <button className="btn sm primary" onClick={dismiss}>
            Done
          </button>
        </div>
      </section>
    );
  }

  const title = "Bring your repo to Paradev";
  if (repo?.status === "cloning") {
    const steps = [...github, `Chose ${repo.fullName}`, `Cloning on ${name}…`];
    return (
      <section className="warn-card next-step" aria-label={title} data-next-step={stepKey}>
        <Head title={title} />
        <FollowedSteps steps={steps} done={steps.length - 1} />
        {/* The CLI says nothing of how far it is, so the bar only shows that it works. */}
        <div className="bar indeterminate" role="progressbar" aria-label={`Cloning ${repo.fullName}`}>
          <span />
        </div>
        <p className="small muted">Paradev opens it when it is ready.</p>
        <div className="warn-buttons">
          <button className="btn sm" onClick={() => void run(() => cancelRepo(id))}>
            Cancel
          </button>
        </div>
      </section>
    );
  }

  const steps = canChoose ? [...github, CHOOSE] : ["Sign in to GitHub on this sandbox", CHOOSE];
  return (
    <section className="warn-card next-step" aria-label={title} data-next-step={stepKey}>
      <Head title={title} />
      <FollowedSteps steps={steps} done={github.length} />
      <p className="small muted">
        InstaADE clones it on {name} and opens it in Paradev.
      </p>
      {repo?.status === "failed" && repo.error && (
        <p className="small red" role="alert">
          {repo.error.message}
        </p>
      )}
      <div className="warn-buttons">
        <button className="btn sm" onClick={dismiss}>
          Later
        </button>
        {canChoose ? (
          <button className="btn sm primary" onClick={() => onChooseRepo(id)}>
            Choose a repo
          </button>
        ) : (
          <button className="btn sm primary" disabled={signing} onClick={() => void run(() => githubSignIn(id))}>
            <GitHubMark size={12} />
            Sign in to GitHub
          </button>
        )}
      </div>
    </section>
  );
}
