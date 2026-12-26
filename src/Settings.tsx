import { setStartAtLogin, signOut } from "./api";
import { isConnected, orbsProvider } from "./AmpOrbs";
import { CheckAdesButton } from "./AdeCards";
import { AdeBadge, COMING_SOON, terminalApp } from "./ades";
import { cap, thisComputer } from "./common";
import type { Run } from "./common";
import type { AppState } from "./types";
import T3Proxy from "./T3Proxy";
import UpdatesSection from "./UpdatesSection";

/** One line on Amp orbs in the selected workspace. */
function orbsSummary(state: AppState): string {
  const provider = orbsProvider(state);
  if (!provider) return state.orbs.allowed ? "Not set up" : "Needs a paid plan";
  const status = state.orbs.providerId === provider.id ? state.orbs.status : null;
  return isConnected(status) ? "Connected to Amp" : "Not connected to Amp yet";
}

/** Settings. The organization is picked in the list's footer. */
export default function Settings({ state, run, onOrbs }: { state: AppState; run: Run; onOrbs: () => void }) {
  const name = state.login ?? "Signed in";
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
            {state.orgId && <T3Proxy key={JSON.stringify([state.account, state.orgId])} account={state.account} org={state.orgId} />}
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
