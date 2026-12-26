import { useEffect, useState } from "react";
import { setT3ProxyMode, t3Proxy, toErrorView } from "./api";
import { localAde } from "./ades";
import type { AppState, ProxyMode, SandboxView, T3ProxyView } from "./types";

interface Decision {
  key: string;
  view?: T3ProxyView;
  error?: string;
}

function useT3Proxy(account: number, org: string | null, id: string | null, revision = "") {
  const key = JSON.stringify([account, org, id, revision]);
  const [decision, setDecision] = useState<Decision>();
  useEffect(() => {
    if (org === null && id === null) return;
    let current = true;
    t3Proxy(account, org, id).then(
      (view) => { if (current) setDecision({ key, view }); },
      (e) => { if (current) setDecision({ key, error: toErrorView(e).message }); },
    );
    return () => { current = false; };
  }, [account, org, id, key]);
  return decision?.key === key ? decision : undefined;
}

export function useSandboxPairing(state: AppState, s: SandboxView, enabled: boolean) {
  const desktop = localAde(state, "t3")?.version;
  const decision = useT3Proxy(state.account, enabled ? state.orgId : null, enabled ? s.id : null,
    JSON.stringify([desktop, s.connected, !!state.t3Switch, state.progress?.machineId === s.id]));
  return { desktop, decision, waitingForProxy: enabled && !decision?.view };
}

export function T3Pairing({ decision, desktop }: { decision?: Decision; desktop?: string | null }) {
  const view = decision?.view;
  if (!view) return <div className="group-row small muted" role="status">{decision?.error || "Checking T3 proxy…"}</div>;
  const reasons = {
    tested: desktop ? `Tested with T3 Code ${desktop}.` : "Tested T3 Code version.",
    unverified: desktop ? `T3 Code ${desktop} is unverified.` : "Unknown T3 Code version.",
    unknown: "Unknown T3 Code version.",
    off: "Proxy off.",
    experimental: "Experimental mode allows unverified versions.",
    paired: "T3 Code already uses this local address.",
  };
  return (
    <div className="group-row">
      <div className="fact">
        <span>T3 pairing · {view.proxy ? "Local proxy" : "Direct"}</span>
        <span className="small muted">{reasons[view.reason]} {view.proxy ? "The sandbox can pause when idle." : "An open connection can keep it awake."}</span>
        {view.fromEnv && <span className="small muted">INSTAADE_T3_PROXY sets {view.mode} mode.</span>}
      </div>
    </div>
  );
}

export default function T3Proxy({ account, org }: { account: number; org: string }) {
  const decision = useT3Proxy(account, org, null);
  const [saved, setSaved] = useState<ProxyMode>();
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const view = decision?.view;
  if (!view) return <div className="group-row small muted" role="status">{decision?.error || "Checking T3 proxy…"}</div>;
  const mode = saved ?? view.mode;

  const save = async (mode: ProxyMode) => {
    setSaving(true);
    setError("");
    try {
      await setT3ProxyMode(account, org, mode);
      setSaved(mode);
    } catch (e) {
      setError(toErrorView(e).message);
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="group-row">
      <div className="fact">
        <label htmlFor="t3-proxy">T3 proxy for new pairings</label>
        {mode === "experimental" && <span className="small amber">Allows unverified versions and older bearer sessions.</span>}
        {view.fromEnv && <span className="small muted">INSTAADE_T3_PROXY sets {mode} mode.</span>}
        {error && <span role="alert" className="small red">{error}</span>}
      </div>
      <select id="t3-proxy" className="select" value={mode} disabled={saving || view.fromEnv}
        onChange={(e) => void save(e.target.value as ProxyMode)}>
        <option value="tested">Tested</option>
        <option value="off">Off</option>
        <option value="experimental">Experimental</option>
      </select>
    </div>
  );
}
