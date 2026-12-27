import { useEffect, useState } from "react";
import { getT3ProbeGrace, setStartAtLogin, setT3ProbeGrace, signOut } from "./api";
import { isConnected, orbsProvider } from "./AmpOrbs";
import { CheckAdesButton } from "./AdeCards";
import { AdeBadge, COMING_SOON, terminalApp } from "./ades";
import { cap, thisComputer } from "./common";
import type { Run } from "./common";
import type { AppState } from "./types";
import UpdatesSection from "./UpdatesSection";

/** One line on Amp orbs in the selected workspace. */
function orbsSummary(state: AppState): string {
  const provider = orbsProvider(state);
  if (!provider) return state.orbs.allowed ? "Not set up" : "Needs a paid plan";
  const status = state.orbs.providerId === provider.id ? state.orbs.status : null;
  return isConnected(status) ? "Connected to Amp" : "Not connected to Amp yet";
}

function ProbeGrace({ userId, orgId, workspace }: { userId: number; orgId: string; workspace: string }) {
  const [saved, setSaved] = useState<number | null>(null);
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    let active = true;
    getT3ProbeGrace(userId, orgId).then((seconds) => {
      if (!active) return;
      setSaved(seconds);
      setDraft(String(seconds));
    }, () => {
      if (active) setError("Could not load the grace period. Reopen Settings to retry.");
    });
    return () => { active = false; };
  }, [userId, orgId]);

  const seconds = Number(draft);
  const valid = draft !== "" && Number.isInteger(seconds) && seconds >= 0 && seconds <= 1800;
  const canSave = saved !== null && valid && seconds !== saved && !saving;

  async function save() {
    if (!canSave) return;
    setSaving(true);
    setError("");
    try {
      await setT3ProbeGrace(userId, orgId, seconds);
      setSaved(seconds);
    } catch {
      setError("Could not save the grace period. Try again.");
    } finally {
      setSaving(false);
    }
  }

  return (
    <section className="section">
      <h2 className="section-label">T3 Code · {workspace}</h2>
      <form className="group" onSubmit={(event) => { event.preventDefault(); void save(); }}>
        <div className="group-row">
          <label htmlFor="probe-grace">Probe grace (seconds)</label>
          <input className="input" id="probe-grace" type="number" min={0} max={1800} required
            aria-describedby="probe-grace-info" value={draft} disabled={saved === null || saving}
            onChange={(event) => { setDraft(event.target.value); setError(""); }} />
          <button className="btn sm" disabled={!canSave}>{saving ? "Saving…" : "Save"}</button>
        </div>
      </form>
      <p className="small muted" id="probe-grace-info">
        Keep T3 marked busy after a SQLite error for 0–1800 seconds (default 300). Set 0 for immediate fallback.
        The change takes effect at the next sandbox version check. Saving alone does not wake the sandbox or restart T3.
      </p>
      {error && <p role="alert" className="small">{error}</p>}
    </section>
  );
}

/** Settings. The organization is picked in the list's footer. */
export default function Settings({ state, run, onOrbs }: { state: AppState; run: Run; onOrbs: () => void }) {
  const name = state.login ?? "Signed in";
  const workspace = state.orgs.find((org) => org.id === state.orgId);
  const initials = name.trim().charAt(0).toUpperCase();

  return (
    <div className="scroll settings-view">
      <div className="stack">
        <section className="section">
          <h2 className="section-label">Account</h2>
          <div className="group">
            <div className="group-row account-profile">
              <span className="account-avatar" aria-hidden="true">
                {initials}
              </span>
              <div className="account-identity">
                <span className="account-name" title={name}>
                  {name}
                </span>
              </div>
              <button className="btn account-sign-out" onClick={() => run(() => signOut())}>
                Sign out
              </button>
            </div>
          </div>
        </section>

        {state.signedIn && state.userId != null && state.orgId && (
          <ProbeGrace key={`${state.userId}:${state.orgId}`} userId={state.userId} orgId={state.orgId} workspace={workspace?.name ?? state.orgId} />
        )}

        <section className="section">
          <div className="section-head">
            <h2 className="section-label">{cap(thisComputer())}</h2>
            <CheckAdesButton run={run} text />
          </div>
          <div className="group">
            <ul className="ade-list" aria-label={`ADEs on ${thisComputer()}`}>
              {state.ades.map((a) => {
                // Herdr also names Herdr Desktop, which Open uses when it is here.
                const app = terminalApp(state, a.id);
                return (
                  <li key={a.id} className="group-row">
                    <span className="settings-ade-label">
                      <AdeBadge id={a.id} />
                      <span>{a.name}</span>
                    </span>
                    <span className="small muted">
                      {a.version ?? "Not found"}
                      {app && ` · ${[app.name, app.version].filter(Boolean).join(" ")}${app.verified ? "" : ", not verified"}`}
                    </span>
                  </li>
                );
              })}
              {COMING_SOON.map((a) => (
                <li key={a.id} className="group-row">
                  <span className="settings-ade-label">
                    <AdeBadge id={a.id} />
                    <span className="muted">{a.name}</span>
                  </span>
                  <span className="small muted">Coming soon</span>
                </li>
              ))}
            </ul>
            <div className="group-row plain">
              <label htmlFor="login-switch">Start at login</label>
              <button
                id="login-switch"
                role="switch"
                aria-checked={state.startAtLogin}
                className="switch"
                onClick={() => run(() => setStartAtLogin(!state.startAtLogin))}
              >
                <span />
              </button>
            </div>
          </div>
        </section>

        <section className="section">
          <h2 className="section-label">Amp orbs</h2>
          <div className="group">
            <div className="group-row">
              <div className="fact">
                <span>Run Amp threads on instabox</span>
                <span className="small muted">{orbsSummary(state)}</span>
              </div>
              <button className="btn sm" onClick={onOrbs}>
                {orbsProvider(state) ? "Status" : "Set up"}
              </button>
            </div>
          </div>
        </section>

        {state.update && <UpdatesSection update={state.update} />}
      </div>
    </div>
  );
}
