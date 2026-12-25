import { readSignIns, signIn } from "./api";
import { SignInExits, SignInLink, signInPurpose } from "./Accounts";
import type { Run } from "./common";
import type { AppState } from "./types";
import { SignedOutUpdate } from "./UpdatesSection";
import symbol from "./assets/sign-in/instabox-symbol.svg";
import github from "./assets/sign-in/github.svg";
import google from "./assets/sign-in/google.svg";

/** Sign-in. An ADE is never asked for here: AdePicker asks once, after sign-in. */
export default function Setup({ state, run }: { state: Pick<AppState, "signInCode" | "signInUrl" | "accounts" | "accountId" | "keychainRefused" | "update">; run: Run }) {
  // A saved sign-in that can still be read goes before a new one.
  const provider = `btn sign-in-provider${state.keychainRefused ? "" : " primary"}`;
  // Sign-in has no bar: its empty space drags the window. Its text and buttons do not.
  return (
    <div className="setup" data-tauri-drag-region>
      <div className="brand-block">
        <div className="sign-in-logo" role="img" aria-label="InstaADE">
          <img className="sign-in-symbol" src={symbol} alt="" />
          <span className="sign-in-name" aria-hidden="true">InstaADE</span>
        </div>
        <p className="muted">{signInPurpose(state) ?? "Run any ADE on an InstaBox Sandbox."}</p>
      </div>
      <div className="sign-in">
        {state.keychainRefused && (
          <button className="btn primary lg" onClick={() => run(() => readSignIns())}>
            Try again
          </button>
        )}
        <button className={provider} onClick={() => run(() => signIn(state.accountId, "github"))}>
          <span className="sign-in-provider-label">
            <img className="sign-in-github" src={github} alt="" />
            Sign in with GitHub
          </span>
        </button>
        <button className={provider} onClick={() => run(() => signIn(state.accountId, "google"))}>
          <span className="sign-in-provider-label">
            <img src={google} alt="" />
            Sign in with Google
          </span>
        </button>
        {state.signInCode && (
          <p className="sign-in-code" role="status">
            Waiting for sign-in in your browser. Your code is <strong className="code">{state.signInCode}</strong>
          </p>
        )}
        {/* The first sign-in on a computer has no other account to keep apart. */}
        {state.signInUrl && state.accounts.length > 0 && <SignInLink url={state.signInUrl} run={run} />}
        <SignInExits state={state} run={run} />
      </div>
      <SignedOutUpdate update={state.update} />
    </div>
  );
}
