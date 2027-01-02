import { useEffect, useId, useState } from "react";
import {
  agentSignIn,
  agentStatus,
  cancelMacSchedule,
  copyT3PairingLink,
  leaveQueue,
  openSsh,
  openT3Code,
  pairAgain,
  pause,
  reinstallT3,
  resize,
  resume,
  setAutoSleep,
  sshCommand,
  T3_DOWNLOAD_URL,
  toErrorView,
} from "./api";
import type { Agent } from "./api";
import { adeName, hasAde, localAde, onThisComputer, OWN_T3, pairs, terminalApp } from "./ades";
import type { Mode } from "./ades";
import { AGENTS, agentKey, copyText, dotState, isAsleep, isFree, NoAnswer, notReady, openExternal, sandboxLabel, StateDot, thisComputer } from "./common";
import type { AgentCache, OnAgentStatus, Run } from "./common";
import { Check, Copy, Plus, Terminal } from "./icons";
import claudeLogo from "./assets/agents/claude-code.svg";
import codexLogo from "./assets/agents/codex.svg";
import { GitHubSection, GitHubStep } from "./GitHubSignIn";
import { billingText, canHave, desktopUrl, minimumEnd, sizesFor, statusLine, stops, waitsInLine } from "./mac";
import NextSteps from "./NextSteps";
import Progress from "./Progress";
import { recall } from "./remembered";
import TerminalOpen from "./TerminalOpen";
import type { AdeId, AppState, SandboxView } from "./types";
import AdeLogo from "./AdeLogo";

const agentLogos: Record<Agent, string> = { claude: claudeLogo, codex: codexLogo };

interface Props {
  state: AppState;
  sandbox: SandboxView;
  run: Run;
  mode: Mode;
  agents: AgentCache;
  onAgentStatus: OnAgentStatus;
  onOpen: (id: string, ade: AdeId) => void;
  onConnect: (id: string, ade: AdeId) => void;
  /** Opens the repo picker of Paradev's repo step on the sandbox. */
  onChooseRepo: (id: string) => void;
  onDelete: (s: SandboxView) => void;
  /** Starts or stops a Mac, and asks first when that decides what it costs. */
  onMacPower: (s: SandboxView) => Promise<unknown>;
}

export function formatMinutes(m: number): string {
  const h = Math.floor(m / 60);
  const r = m % 60;
  if (h === 0) return `${r} m`;
  return r === 0 ? `${h} h` : `${h} h ${r} m`;
}

/** Keep the existing ability to add an installed ADE without switching modes first. */
function ConnectAdes({ state, s, onConnect }: { state: AppState; s: SandboxView; onConnect: (id: string, ade: AdeId) => void }) {
  const more = state.ades.filter((a) => a.version !== null && !hasAde(s, a.id) && !(a.id === "t3" && s.ownT3) && canHave(s, a.id));
  if (!more.length) return null;
  return (
    <div className="chips" aria-label="Connect another ADE">
      {more.map((a) => (
        <button key={a.id} className="chip add" aria-label={`Install ${a.name} on ${s.name}`} disabled={notReady(s)} onClick={() => onConnect(s.id, a.id)}>
          <Plus />{a.name}
        </button>
      ))}
    </div>
  );
}

interface AgentRowProps {
  id: string;
  running: boolean;
  agent: Agent;
  label: string;
  signedIn: boolean | undefined;
  run: Run;
  onStatus: OnAgentStatus;
}

function AgentRow({ id, running, agent, label, signedIn, run, onStatus }: AgentRowProps) {
  const [failed, setFailed] = useState(false);
  const check = () => {
    setFailed(false);
    // One check per open or sign-in. It runs a command on the sandbox, so it never polls.
    return agentStatus(id, agent).then(
      (v) => onStatus(id, agent, v),
      // A check that fails says nothing new.
      () => setFailed(true),
    );
  };
  useEffect(() => {
    if (running) void check();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, running, agent]);
  const last = signedIn ?? (recall(id, agent) !== null || null);
  return (
    <div className="group-row">
      <span className="agent-label"><img src={agentLogos[agent]} alt="" aria-hidden="true" />{label}</span>
      {last === null && running ? (
        <NoAnswer failed={failed} again={check} />
      ) : last ? (
        <span className="ok">
          <Check />
          Signed in
        </span>
      ) : (
        <button className="btn primary" disabled={!running} onClick={() => run(() => agentSignIn(id, agent).then(check))}>
          Sign in
        </button>
      )}
    </div>
  );
}

/** What its status line says, with the button that changes it. */
function StatusRow({ s, run }: { s: SandboxView; run: Run }) {
  const line = statusLine(s);
  if (!line) return null;
  return (
    <div className="group-row">
      <span className={`small ${(s.mac ?? s.gpu)?.queueExpired ? "amber" : "muted"}`}>{line}</span>
      {waitsInLine(s) ? (
        <button className="btn" onClick={() => run(() => leaveQueue(s.id))}>
          Leave queue
        </button>
      ) : (
        s.mac?.canCancel && (
          <button className="btn" onClick={() => run(() => cancelMacSchedule(s.id))}>
            {s.mac.deletesAt ? "Cancel delete" : "Cancel stop"}
          </button>
        )
      )}
    </div>
  );
}

/** The power of a Mac. It starts and stops, and has one size, no auto sleep, and a price. */
function MacPower({ s, run, onMacPower }: { s: SandboxView; run: Run; onMacPower: Props["onMacPower"] }) {
  const mac = s.mac!;
  const [pending, setPending] = useState(false);
  const power = () => {
    setPending(true);
    void onMacPower(s).finally(() => setPending(false));
  };
  return (
    <>
      <div className="group-row plain">
        <span>Size</span>
        <span className="small muted">
          {mac.sizeName} · {s.size}
        </span>
      </div>
      <div className="group-row plain">
        <span>Billing</span>
        <span className="small muted">{billingText(mac)}</span>
      </div>
      <StatusRow s={s} run={run} />
      {(s.state === "running" || isAsleep(s)) && (
        <div className="group-row">
          <span>{s.state === "running" ? "Stop now" : "Start now"}</span>
          <button className="btn" disabled={pending} onClick={power}>
            {s.state === "running" ? "Stop" : "Start"}
          </button>
        </div>
      )}
    </>
  );
}

/** The SSH box: nothing asked yet, the login command, or why it could not be made. */
type Ssh = { command: string } | { error: string } | null;

export default function Details({ state, sandbox: s, run, mode, agents, onAgentStatus, onOpen, onConnect, onChooseRepo, onDelete, onMacPower }: Props) {
  const free = isFree(s, state.tier);
  // Pairing and reconnect controls follow the selected ADE; the connection list shows every ADE.
  const ade = mode === "instabox" || !canHave(s, mode) ? null : mode;
  const sizes = sizesFor(state, s);
  const has = !!ade && hasAde(s, ade);
  const paired = !!ade && pairs(ade) && has && s.connected;
  const running = s.state === "running";
  const sizeId = useId();
  const sleepId = useId();
  const powerId = useId();
  const connectedAdeId = useId();
  const [ssh, setSsh] = useState<Ssh>(null);
  const [copied, setCopied] = useState(false);
  const [linkCopy, setLinkCopy] = useState<"idle" | "pending" | "copied">("idle");
  useEffect(() => {
    if (linkCopy !== "copied") return;
    const timer = setTimeout(() => setLinkCopy("idle"), 2000);
    return () => clearTimeout(timer);
  }, [linkCopy]);
  const copyLink = async () => {
    setLinkCopy("pending");
    const ok = await run(() => copyT3PairingLink(s.id));
    setLinkCopy(ok ? "copied" : "idle");
  };
  // Resize starts at the sandbox's own size, so Apply shows only once another is picked.
  const [newSize, setNewSize] = useState(s.size);
  // The size just applied, until the sandbox reports it.
  const [applied, setApplied] = useState<string | null>(null);
  useEffect(() => {
    setNewSize(s.size);
    setApplied(null);
  }, [s.size]);
  const resizePending = newSize !== s.size && newSize !== applied && !free;
  // The auto sleep just picked, until the command settles.
  const [sleepPick, setSleepPick] = useState<number | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const progress = state.progress?.machineId === s.id ? state.progress : null;
  /** Why an ADE without its app here has no Open. */
  const notHere = (id: AdeId) => `Not ${localAde(state, id) ? "installed" : "available"} on ${thisComputer()}`;

  // Asked only when the user asks: each new command may mint a 30-day token.
  const fetchSsh = () =>
    sshCommand(s.id).then(
      (command) => {
        setSsh({ command });
        return command;
      },
      (e) => {
        setSsh({ error: toErrorView(e).message });
        throw e;
      },
    );
  const copy = () => {
    const text = ssh && "command" in ssh ? Promise.resolve(ssh.command) : fetchSsh();
    copyText(text).then(
      () => setCopied(true),
      () => {},
    );
  };

  const sleepKnown = state.sleepChoices.some((c) => c.seconds === s.autoSleep.seconds);
  const sleepValue = sleepPick !== null ? String(sleepPick) : sleepKnown ? String(s.autoSleep.seconds) : "current";
  const pickSleep = (v: number) => {
    setSleepPick(v);
    void run(() => setAutoSleep(s.id, v)).then(() => setSleepPick(null));
  };

  return (
    <>
      <div className="scroll">
        <div className="stack">
          <NextSteps state={state} id={s.id} run={run} mode={mode} onChooseRepo={onChooseRepo} />
          <GitHubStep state={state} id={s.id} run={run} mode={mode} />
          <section className="section" aria-labelledby={powerId}>
            <h2 id={powerId} className="section-label">Power</h2>
            <div className="group">
              <div className="group-row power-status" role="group" aria-label="Machine status">
                <span>Status</span>
                <span className="power-status-label"><StateDot state={dotState(s)} /><span>{sandboxLabel(s)}</span></span>
              </div>
              {s.mac ? <MacPower s={s} run={run} onMacPower={onMacPower} /> : (
                <>
                  <StatusRow s={s} run={run} />
                  <div className="group-row">
                    <label htmlFor={sleepId}>Auto sleep</label>
                    <select id={sleepId} className="select" value={sleepValue} disabled={free} onChange={(e) => pickSleep(Number(e.target.value))}>
                      {!sleepKnown && (
                        <option value="current" disabled>
                          {s.autoSleep.label}
                        </option>
                      )}
                      {state.sleepChoices.map((c) => (
                        <option key={c.seconds} value={c.seconds}>
                          {c.label}
                        </option>
                      ))}
                    </select>
                  </div>
                  {s.gpu ? (
                    <div className="group-row plain">
                      <span>Size</span>
                      <span className="small muted">
                        {s.gpu.name} · {s.size}
                      </span>
                    </div>
                  ) : <div className="group-row">
                    <label htmlFor={sizeId}>Size</label>
                    <select id={sizeId} className="select" value={newSize} disabled={free} onChange={(e) => setNewSize(e.target.value)}>
                      {!sizes.some((z) => z.label === s.size) && (
                        <option value={s.size} disabled>
                          {s.size}
                        </option>
                      )}
                      {sizes.map((z) => (
                        <option key={z.label} value={z.label}>
                          {z.label}
                        </option>
                      ))}
                    </select>
                  </div>}
                  {resizePending && (
                    <div className="group-row">
                      <span className="small amber">Restarts the sandbox</span>
                      <span className="row-buttons">
                        <button className="btn" onClick={() => setNewSize(s.size)}>
                          Cancel
                        </button>
                        <button
                          className="btn primary"
                          onClick={() => {
                            const z = sizes.find((x) => x.label === newSize);
                            if (!z) return;
                            const before = s.size;
                            setApplied(newSize);
                            void run(() => resize(s.id, z.vcpus, z.memMiB)).then((ok) => {
                              if (ok) return;
                              setApplied(null);
                              setNewSize(before);
                            });
                          }}
                        >
                          Apply
                        </button>
                      </span>
                    </div>
                  )}
                  {running && (
                    <div className="group-row">
                      <span>{stops(s) ? "Stop" : "Pause"} now</span>
                      <button className="btn" onClick={() => run(() => pause(s.id))}>
                        {stops(s) ? "Stop" : "Pause"}
                      </button>
                    </div>
                  )}
                  {isAsleep(s) && (
                    <div className="group-row">
                      <span>{stops(s) ? "Start" : "Resume"} now</span>
                      <button className="btn" onClick={() => run(() => resume(s.id))}>
                        {stops(s) ? "Start" : "Resume"}
                      </button>
                    </div>
                  )}
                </>
              )}
            </div>
          </section>

          <section className="section" aria-labelledby={connectedAdeId}>
            <h2 id={connectedAdeId} className="section-label">Connected ADE</h2>
            <div className="group connected-ade-group">
              {s.ownT3 && (
                <div className="group-row connected-ade-row">
                  <div className="connected-ade-name">
                    <AdeLogo ade="t3" decorative />
                    <div className="fact">
                      <span>{adeName(state, "t3")}</span>
                      <span className="small muted">{OWN_T3}</span>
                    </div>
                  </div>
                  <div className="connected-ade-state">
                    {onThisComputer(state, "t3") ? (
                      <button className="btn primary sm" title="Open T3 Code" aria-label="Open T3 Code" onClick={() => run(openT3Code)}>
                        Open
                      </button>
                    ) : (
                      <span className="small muted">{notHere("t3")}</span>
                    )}
                  </div>
                </div>
              )}
              {s.ades.length ? s.ades.map((id) => {
                const needsUpdate = id === "t3" && (s.updatePending || s.desktopBehind);
                // Herdr opens in Herdr Desktop when it is here, and in Terminal one click away.
                // The row names Herdr Desktop only when it fails its check, so Open fails.
                const app = terminalApp(state, id);
                return (
                  <div className="group-row connected-ade-row" key={id}>
                    <div className="connected-ade-name">
                      <AdeLogo ade={id} decorative />
                      <div className="fact">
                        <span className="connected-ade-title">
                          <span>{adeName(state, id)}</span>
                          {needsUpdate && <span className="small amber">Needs update</span>}
                        </span>
                        {id === "t3" && s.t3Version && <span className="small muted">{s.t3Version}</span>}
                        {app && !app.verified && <span className="small amber">{app.name} could not be verified</span>}
                      </div>
                    </div>
                    <div className="connected-ade-state">
                      {onThisComputer(state, id) && (
                        <TerminalOpen state={state} id={s.id} ade={id} disabled={notReady(s) || !!progress} run={run} />
                      )}
                      {needsUpdate && !progress && (
                        <button className="btn sm" disabled={notReady(s)}
                          title={s.desktopBehind ? `Update T3 Code on ${thisComputer()}` : "Update T3 Code on this sandbox"}
                          onClick={() => s.desktopBehind ? openExternal(localAde(state, "t3")?.downloadUrl ?? T3_DOWNLOAD_URL) : run(() => reinstallT3(s.id))}>
                          Update
                        </button>
                      )}
                      {onThisComputer(state, id) ? (
                        <button className="btn primary sm" title={`Open in ${adeName(state, id)}`} aria-label={`Open in ${adeName(state, id)}`}
                          disabled={notReady(s) || !!progress}
                          onClick={() => onOpen(s.id, id)}>
                          Open
                        </button>
                      ) : (
                        <span className="small muted">
                          {notHere(id)}
                        </span>
                      )}
                    </div>
                  </div>
                );
              }) : !s.ownT3 && <div className="group-row"><span className="small muted">No ADE connected</span></div>}
            </div>
            {progress && <Progress state={state} run={run} mode={mode} onConnect={onConnect} />}
          </section>

          {ade && !has && !(ade === "t3" && s.ownT3) && (
            <button className="btn primary lg" disabled={notReady(s)} onClick={() => onConnect(s.id, ade)}>
              Install {adeName(state, ade)}
            </button>
          )}

          {ade && <ConnectAdes state={state} s={s} onConnect={onConnect} />}

          <section className="section">
            <h2 className="section-label">Agents</h2>
            <div className="group">
              {AGENTS.map((a) => (
                <AgentRow
                  key={a.id}
                  id={s.id}
                  running={running}
                  agent={a.id}
                  label={a.label}
                  signedIn={agents[agentKey(s.id, a.id)]}
                  run={run}
                  onStatus={onAgentStatus}
                />
              ))}
            </div>
            {(s.mac || s.windows) && running && <p className="small muted">The first sign-in installs the agent, which can take a minute.</p>}
          </section>

          {(s.mac || s.windows) && (
            <section className="section">
              <h2 className="section-label">Desktop</h2>
              <div className="group">
                <div className="group-row">
                  <span className="small muted">Opens in your browser</span>
                  <button className="btn" disabled={!running} onClick={() => openExternal(desktopUrl(s.id))}>
                    Open desktop
                  </button>
                </div>
              </div>
            </section>
          )}

          <GitHubSection state={state} sandbox={s} run={run} />

          <section className="section">
            <h2 className="section-label">SSH</h2>
            <div className="ssh">
              {ssh && "command" in ssh ? (
                <code className="ssh-box" title={ssh.command}>
                  <span>{ssh.command}</span>
                </code>
              ) : (
                <button className="ssh-box show" onClick={() => void fetchSsh().catch(() => {})}>
                  <span>Show command</span>
                </button>
              )}
              <button className="icon-btn boxed" aria-label={copied ? "Copied" : "Copy SSH command"} onClick={copy}>
                {copied ? <Check /> : <Copy />}
              </button>
              <button className="icon-btn boxed" aria-label="Open in Terminal" onClick={() => run(() => openSsh(s.id))}>
                <Terminal />
              </button>
            </div>
            {ssh && "error" in ssh && (
              <p className="small red" role="alert">
                {ssh.error}
              </p>
            )}
          </section>

          {paired && (
            <div className="pair">
              <button className="btn md" onClick={() => run(() => pairAgain(s.id))}>
                Pair again
              </button>
              <button className="btn md" disabled={linkCopy === "pending"} onClick={copyLink} aria-live="polite">
                {linkCopy === "copied" ? "Copied!" : "Copy pairing link"}
              </button>
              {!s.desktopBehind && (
                <button className="btn md" onClick={() => run(() => reinstallT3(s.id))}>
                  Reinstall T3
                </button>
              )}
            </div>
          )}
          {ade && !pairs(ade) && has && (
            // cmux installs nothing to reinstall: Reconnect runs its prep again and opens it.
            // Paradev's Reconnect checks its host again. When the host does not run, Paradev's
            // CLI sets it up, or the user does in Paradev. Paseo's runs its setup again, which
            // starts a stopped daemon; Rex's does too, for its server. Herdr's and Amp's install
            // the ADE again when the sandbox lost it, and open it.
            <div className="pair">
              <button className="btn md" disabled={notReady(s)} onClick={() => onConnect(s.id, ade)}>
                Reconnect
              </button>
            </div>
          )}

          {free && (
            <p className="free-line">
              <span>Free plan</span>
              <span>
                {s.cooldownMinutes !== null
                  ? `Cooling down, ready in about ${s.cooldownMinutes} min`
                  : s.runLeftMinutes !== null
                    ? `Can run ${formatMinutes(s.runLeftMinutes)} more`
                    : "Runs up to 8 h at a time"}
              </span>
            </p>
          )}

          <hr className="delete-divider" />
          <button className="btn text red lg" onClick={() => (confirmDelete || minimumEnd(s) ? onDelete(s) : setConfirmDelete(true))}>
            {confirmDelete ? "Confirm delete" : "Delete sandbox"}
          </button>
        </div>
      </div>
    </>
  );
}
