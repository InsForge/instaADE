import { useCallback, useEffect, useId, useState } from "react";
import { recall } from "./remembered";
import { githubCancel, githubDone, githubLater, githubOpenPage, githubSignIn, githubStatus, toErrorView } from "./api";
import { stepShows } from "./ades";
import type { Mode } from "./ades";
import { copyText, NoAnswer } from "./common";
import type { Run } from "./common";
import { Check, Copy, GitHubMark, Spinner } from "./icons";
import type { AppState, GithubView, SandboxView } from "./types";

const STEP_1 = "Click Sign in to GitHub";
const STEP_2 = "In the browser, paste the code and click Authorize";

/** What the app knows of GitHub on sandbox `id`, if anything. */
export const githubOf = (state: AppState, id: string) => state.github.find((g) => g.sandboxId === id);

/** Paradev's repo step shows on sandbox `id` in `mode` (`stepShows`). It is the one Paradev
 * block there: its first step offers the GitHub sign-in, shows it while it runs and names the
 * account it ended with (`ParadevRepoStep`). */
export function repoStepShows(state: AppState, id: string, mode: Mode): boolean {
  return state.nextSteps.some((n) => n.sandboxId === id && n.ade === "paradev" && n.kind === "addRepo" && stepShows(n, mode));
}

/** The block shows an offer while gh is known to be signed out on a running sandbox and the user
 * did not click Later; a sign-in while it runs; and the account it ended with, until Done. None
 * of it while Paradev's repo step shows on the sandbox, which does all of this itself. A pick
 * that hides the repo step shows this block in its place: the sign-in is for every ADE. */
function blockShows(state: AppState, g: GithubView | undefined, s: SandboxView, mode: Mode): g is GithubView {
  if (repoStepShows(state, s.id, mode)) return false;
  switch (g?.status) {
    case "signedOut":
      return s.state === "running" && !g.later;
    case "starting":
    case "stopping":
    case "signing":
      return true;
    case "signedIn":
      return g.commitsAs !== null;
    default:
      return false;
  }
}

function Head({ title }: { title: string }) {
  return (
    <div className="warn-head">
      <GitHubMark />
      <h3 className="next-step-title strong">{title}</h3>
    </div>
  );
}

/** A step done: a tick, and its text in the muted color. */
function Ticked({ text }: { text: string }) {
  return (
    <li className="done" aria-label={`Done: ${text}`}>
      <span className="next-step-marker" aria-hidden="true">
        <Check />
      </span>
      <span>{text}</span>
    </li>
  );
}

const authorize = (
  <>
    In the browser, paste the code and click <span className="strong">Authorize</span>
  </>
);

/** The offer: the two steps, Later and Sign in to GitHub. While a sign-in starts or stops, both
 * wait. */
function Offer({ g, name, run }: { g: GithubView; name: string; run: Run }) {
  const starting = g.status === "starting" || g.status === "stopping";
  return (
    <section className="warn-card next-step github-step" aria-label={`Sign in to GitHub on ${name}`}>
      <Head title={`Sign in to GitHub on ${name}`} />
      <ol className="dialog-steps">
        <li>
          Click <span className="strong">Sign in to GitHub</span>
        </li>
        <li>{authorize}</li>
      </ol>
      <p className="small muted">So git can clone and push your private repos.</p>
      <div className="warn-buttons">
        <button className="btn sm" disabled={starting} onClick={() => void run(() => githubLater(g.sandboxId))}>
          Later
        </button>
        <button className="btn sm primary" disabled={starting} onClick={() => void run(() => githubSignIn(g.sandboxId))}>
          <GitHubMark size={12} />
          Sign in to GitHub
        </button>
      </div>
    </section>
  );
}

/** What a sign-in that waits for the user on GitHub's page shows: the code with Copy, where the
 * page and the code are, and Waiting for GitHub with Cancel and Open page again. Its block is
 * keyed by the code, so a new code starts from what the app copied. */
export function SignInWait({ g, run }: { g: GithubView; run: Run }) {
  const [copied, setCopied] = useState(g.copied);
  const [error, setError] = useState<string | null>(null);
  const copy = () => {
    setError(null);
    copyText(Promise.resolve(g.code ?? "")).then(
      () => setCopied(true),
      (e) => {
        setCopied(false);
        setError(toErrorView(e).message);
      },
    );
  };
  return (
    <>
      <div className="github-box github-code">
        <div className="github-code-text">
          <span className="github-code-label">Your code</span>
          <span className="github-code-value">{g.code}</span>
        </div>
        <button className="btn sm" aria-label={copied ? "Copied" : "Copy code"} onClick={copy}>
          {copied ? <Check /> : <Copy />}
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
      {error && (
        <p className="small red" role="alert">
          {error}
        </p>
      )}
      <p className="small muted">
        {copied ? "GitHub's sign-in page is open in your browser. The code is on your clipboard." : "GitHub's sign-in page is open in your browser."}
      </p>
      <div className="github-wait">
        <span className="github-waiting small muted">
          <Spinner />
          Waiting for GitHub…
        </span>
        <span className="warn-buttons">
          <button className="btn sm text muted" onClick={() => void run(() => githubCancel(g.sandboxId))}>
            Cancel
          </button>
          <button className="btn sm" onClick={() => void run(() => githubOpenPage(g.sandboxId))}>
            Open page again
          </button>
        </span>
      </div>
    </>
  );
}

/** A sign-in that waits for the user on GitHub's page: the code, Cancel and Open page again. */
function Signing({ g, name, run }: { g: GithubView; name: string; run: Run }) {
  return (
    <section className="warn-card next-step github-step" aria-label={`Sign in to GitHub on ${name}`}>
      <Head title={`Sign in to GitHub on ${name}`} />
      <ol className="dialog-steps followed">
        <Ticked text={STEP_1} />
        <li className="current" aria-current="step">
          <span className="next-step-marker" aria-hidden="true">
            <span className="next-step-dot" />
          </span>
          <span>{authorize}</span>
        </li>
      </ol>
      <SignInWait g={g} run={run} />
    </section>
  );
}

/** The account a sign-in ended with, and who commits are by, until Done. */
function SignedIn({ g, name, run }: { g: GithubView; name: string; run: Run }) {
  const who = g.commitsAs!;
  return (
    <section className="warn-card next-step github-step ok-card" aria-label={`Signed in to GitHub on ${name}`}>
      <Head title={`Signed in to GitHub on ${name}`} />
      <ol className="dialog-steps followed">
        <Ticked text={STEP_1} />
        <Ticked text={STEP_2} />
      </ol>
      <dl className="github-box github-account">
        <dt>Account</dt>
        <dd className="strong">{g.login}</dd>
        <dt>Commits as</dt>
        <dd className="soft">
          <span>{who.name}</span>
          <span>{who.email}</span>
        </dd>
      </dl>
      <p className="small muted">git clone and git push now work on {name}.</p>
      <div className="warn-buttons">
        <button className="btn sm primary" onClick={() => void run(() => githubDone(g.sandboxId))}>
          Done
        </button>
      </div>
    </section>
  );
}

/** Signing GitHub in on sandbox `id`, under its row and at the top of its details, after the ADE
 * next steps: the offer, the sign-in while it runs, then the account until Done. */
export function GitHubStep({ state, id, run, mode }: { state: AppState; id: string; run: Run; mode: Mode }) {
  const s = state.sandboxes.find((x) => x.id === id);
  const g = githubOf(state, id);
  if (!s || !blockShows(state, g, s, mode)) return null;
  if (g.status === "signing") return <Signing key={g.code} g={g} name={s.name} run={run} />;
  if (g.status === "signedIn") return <SignedIn g={g} name={s.name} run={run} />;
  return <Offer g={g} name={s.name} run={run} />;
}

/** The GitHub section of a sandbox's details: always there, whatever Later says. Opening the
 * details checks GitHub once on a running sandbox, never more. */
export function GitHubSection({ state, sandbox: s, run }: { state: AppState; sandbox: SandboxView; run: Run }) {
  const labelId = useId();
  const g = githubOf(state, s.id);
  const running = s.state === "running";
  const [answer, setAnswer] = useState<"in" | "failed" | null>(null);
  const check = useCallback(() => {
    setAnswer(null);
    // It runs a command on the sandbox, so it never polls.
    githubStatus(s.id).then(() => setAnswer("in"), () => setAnswer("failed"));
  }, [s.id]);
  useEffect(() => {
    if (running) check();
  }, [check, running]);
  const last = g ? null : recall(s.id, "github");
  const missing = g?.status === "missing";
  const signedIn = g?.status === "signedIn" || last !== null;
  const busy = g?.status === "starting" || g?.status === "stopping" || g?.status === "signing";
  const line = missing ? "GitHub CLI is not installed" : signedIn && (g?.login || last) ? g?.login || last : "For git clone and push";
  return (
    <section className="section" aria-labelledby={labelId}>
      <h2 id={labelId} className="section-label">
        GitHub
      </h2>
      <div className="group">
        <div className="group-row github-row">
          <span className="agent-label">
            <GitHubMark size={20} />
            <span className="fact">
              <span>GitHub</span>
              <span className="small muted">{line}</span>
            </span>
          </span>
          {signedIn ? (
            <span className="ok">
              <Check />
              Signed in
            </span>
          ) : missing ? null : !g && running && answer !== "in" ? (
            <NoAnswer failed={answer === "failed"} again={check} />
          ) : (
            <button className="btn primary" disabled={!running || busy} onClick={() => void run(() => githubSignIn(s.id))}>
              Sign in
            </button>
          )}
        </div>
      </div>
    </section>
  );
}
