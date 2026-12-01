import { cancelRepo, dismissNextStep, githubSignIn, openSession } from "./api";
import AdeLogo from "./AdeLogo";
import type { Run } from "./common";
import FollowedSteps from "./FollowedSteps";
import { githubOf, SignInWait } from "./GitHubSignIn";
import { GitHubMark } from "./icons";
import type { AppState, NextStepView } from "./types";

const SIGN_IN = "Sign in to GitHub on this sandbox";
const AUTHORIZE = "In the browser, paste the code and click Authorize";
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
 * Paradev's one block once its host runs: bring a repo there. Step 1 signs GitHub in on the
 * sandbox, with the code and the wait in this block, which also gives git there a name and
 * email. Step 2 picks a repo in InstaADE's picker, which Paradev's CLI clones on the sandbox and
 * Paradev opens. Once the sign-in ends, step 2 is next, with no second Open. While it clones,
 * Cancel kills the CLI. Once Paradev opened it, the block turns green until Done. Later and Done
 * take it off as Done on any next step does. No repo? Open a session opens the sandbox's session
 * in Paradev instead, to prompt without a repo. The GitHub block does not show next to this one.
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
  // A sign-in starts, waits for the user on GitHub's page, or stops after Cancel.
  const waits = g?.status === "starting" || g?.status === "stopping" || g?.status === "signing";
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

  // Step 1 says what is true now: sign in, the code waits on GitHub's page, or signed in.
  const steps = canChoose ? [...github, CHOOSE] : [g?.status === "signing" ? AUTHORIZE : SIGN_IN, CHOOSE];
  return (
    <section className="warn-card next-step" aria-label={title} data-next-step={stepKey}>
      <Head title={title} />
      <FollowedSteps steps={steps} done={github.length} />
      {g?.status === "signing" ? (
        <SignInWait key={g.code} g={g} run={run} />
      ) : (
        <p className="small muted">
          {canChoose
            ? `InstaADE clones it on ${name} and opens it in Paradev.`
            : `Signing in also sets git's name and email on ${name}. Then InstaADE clones your repo there and opens it in Paradev.`}
        </p>
      )}
      {repo?.status === "failed" && repo.error && (
        <p className="small red" role="alert">
          {repo.error.message}
        </p>
      )}
      {g?.status !== "signing" && (
        <>
          <div className="warn-buttons">
            <button className="btn sm" disabled={waits} onClick={dismiss}>
              Later
            </button>
            {canChoose ? (
              <button className="btn sm primary" onClick={() => onChooseRepo(id)}>
                Choose a repo
              </button>
            ) : (
              <button className="btn sm primary" disabled={waits} onClick={() => void run(() => githubSignIn(id))}>
                <GitHubMark size={12} />
                Sign in to GitHub
              </button>
            )}
          </div>
          {/* The way without a repo, small and apart from the step's own buttons. */}
          <div className="repo-step-more">
            <button className="btn sm text muted" disabled={waits} onClick={() => void run(() => openSession(id))}>
              No repo? Open a session
            </button>
          </div>
        </>
      )}
    </section>
  );
}
