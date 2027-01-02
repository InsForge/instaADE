import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { openUrl } from "./api";
import type { Agent } from "./api";
import { stops, waitsInLine } from "./mac";
import type { SandboxView, ViewState } from "./types";

/** Runs a command; a failure shows in the app. Resolves true when the command succeeded. */
export type Run = (f: () => Promise<unknown>) => Promise<boolean>;

export const BUSY: ViewState[] = ["creating", "waking", "pausing", "deleting"];

const STATE_LABEL: Record<ViewState, string> = {
  creating: "Creating",
  running: "Running",
  paused: "Paused",
  stopped: "Stopped",
  waking: "Waking",
  pausing: "Pausing",
  error: "Error",
  deleting: "Deleting",
};

export const stateLabel = (s: ViewState) => STATE_LABEL[s] ?? s;

/** What the state of one that stops and starts reads, where the others pause and wake. */
const STOPS_LABEL: Partial<Record<ViewState, string>> = { creating: "Starting", waking: "Starting", pausing: "Stopping" };

/** The state of the sandbox in words. */
export const sandboxLabel = (s: SandboxView) =>
  waitsInLine(s) ? `Waiting for a ${s.mac ? "Mac" : "GPU"}` : ((stops(s) && STOPS_LABEL[s.state]) || stateLabel(s.state));

/** The state its dot shows: one in line is stopped, but on its way. */
export const dotState = (s: SandboxView): ViewState => (waitsInLine(s) ? "waking" : s.state);

export const cap = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** What the UI calls the computer it runs on: "this PC" on Windows, "this computer" on Linux, else "this Mac". */
export const thisComputer = () => {
  const ua = navigator.userAgent;
  if (ua.includes("Windows")) return "this PC";
  if (ua.includes("Linux")) return "this computer";
  return "this Mac";
};

/** It can be resumed or started. One in line starts by itself. */
export const isAsleep = (s: SandboxView) => !waitsInLine(s) && (s.state === "paused" || s.state === "stopped");

/** No ADE can be set up or opened on it now: it is busy or in line, or a Mac that only its Start starts. */
export const notReady = (s: SandboxView) => waitsInLine(s) || BUSY.includes(s.state) || (!!s.mac && s.state !== "running");

/** The free plan fixes size and auto sleep. */
export const isFree = (s: SandboxView, tier: string) => s.free || tier === "free";

export function StateDot({ state }: { state: ViewState }) {
  return <span className={`dot ${state}`} aria-hidden="true" />;
}

export const AGENTS: { id: Agent; label: string }[] = [
  { id: "claude", label: "Claude Code" },
  { id: "codex", label: "Codex" },
];

/** Agent sign-in results the details view fetched, by agentKey. The list only reads them. */
export type AgentCache = Record<string, boolean>;
export const agentKey = (id: string, agent: Agent) => `${id}:${agent}`;
export type OnAgentStatus = (id: string, agent: Agent, signedIn: boolean) => void;

/** Runs `ask` once each time sandbox `id` is open and running, and on `check`. It is a command on
 * the sandbox, so it never polls. Only the newest check counts: its answer goes to `on`. */
export function useCheck<T>(id: string, running: boolean, ask: () => Promise<T>, on?: (found: T) => void) {
  const [answer, setAnswer] = useState<"in" | "failed" | null>(null);
  const newest = useRef(0);
  const check = async () => {
    const n = ++newest.current;
    setAnswer(null);
    const found = await ask().then((v) => ({ v }), () => null);
    if (n !== newest.current) return;
    if (found) on?.(found.v);
    setAnswer(found ? "in" : "failed");
  };
  useEffect(() => {
    if (running) void check();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, running]);
  return { answer, check };
}

/** In place of a check's answer while there is none: it runs, or it `failed` and can run `again`. */
export const NoAnswer = ({ failed, again }: { failed: boolean; again: () => void }) =>
  failed ? <button className="btn" title="The check failed" onClick={again}>Check again</button> : <span className="small muted">Checking…</span>;

export function openExternal(url: string) {
  void openUrl(url).catch(() => {});
}

/** Copies text that may still be loading. WebKit allows this only inside the click, so the write starts now. */
export function copyText(text: Promise<string>): Promise<void> {
  const cb = navigator.clipboard;
  if (!cb) return Promise.reject(new Error("The clipboard is not available"));
  if (typeof ClipboardItem !== "undefined" && typeof cb.write === "function") {
    const blob = text.then((t) => new Blob([t], { type: "text/plain" }));
    return cb.write([new ClipboardItem({ "text/plain": blob })]);
  }
  return text.then((t) => cb.writeText(t));
}

/** One line of status with an optional button on the right. */
export function Line({ tone, text, children }: { tone?: "amber" | "red" | "muted"; text: ReactNode; children?: ReactNode }) {
  return (
    <div className={`line ${tone ?? "muted"}`}>
      <span className="line-text">{text}</span>
      {children && <span className="line-buttons">{children}</span>}
    </div>
  );
}
