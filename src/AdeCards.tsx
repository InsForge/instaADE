import { useEffect, useState } from "react";
import { refreshAdes } from "./api";
import { adeName, inTerminal, localAde } from "./ades";
import { openExternal, thisComputer } from "./common";
import type { Run } from "./common";
import { Alert } from "./icons";
import type { AdeId, AppState } from "./types";

/** Looks for the ADEs on this computer again, and shows that it did. */
export function CheckAdesButton({ run, text }: { run: Run; text?: boolean }) {
  const [phase, setPhase] = useState<"idle" | "checking" | "done">("idle");
  useEffect(() => {
    if (phase !== "done") return;
    const t = setTimeout(() => setPhase("idle"), 1500);
    return () => clearTimeout(t);
  }, [phase]);
  const check = () => {
    setPhase("checking");
    void run(() => refreshAdes()).then((ok) => setPhase(ok ? "done" : "idle"));
  };
  return (
    <button className={`btn check-ades${text ? " text" : ""}`} disabled={phase === "checking"} onClick={check}>
      {phase === "checking" ? "Checking…" : phase === "done" ? "Checked" : "Check again"}
    </button>
  );
}

/** The selected ADE is not on this computer: shown at the top of the list. For Herdr, Amp and Command Code,
 * which run on the sandbox, that is the OpenSSH client. */
export function AdeMissing({ state, ade, run }: { state: AppState; ade: AdeId; run: Run }) {
  const name = adeName(state, ade);
  const url = localAde(state, ade)?.downloadUrl;
  const ssh = inTerminal(ade);
  return (
    <div className="warn-card">
      <div className="warn-head">
        <span className="warn-icon">
          <Alert />
        </span>
        <div className="warn-text">
          <span className="strong">
            {ssh ? "OpenSSH" : name} is not on {thisComputer()}
          </span>
          <span className="small soft">
            {ssh ? `InstaADE opens ${name} in a terminal over SSH. Install the OpenSSH client first.` : `InstaADE opens sandboxes in ${name}. Install it first.`}
          </span>
        </div>
      </div>
      <div className="warn-buttons">
        <CheckAdesButton run={run} text />
        {url && (
          <button className="btn primary" onClick={() => openExternal(url)}>
            {ssh ? "Get OpenSSH" : `Download ${name}`}
          </button>
        )}
      </div>
    </div>
  );
}
