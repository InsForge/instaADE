import type { AdeId, AppState, MacOffer, MacView, SandboxView } from "./types";

/** The ADEs a sandbox of the system can have so far (Rust: `app::runs_on`). */
export const runsOn = (system: "linux" | "windows" | "mac", ade: AdeId) =>
  system === "linux" || ade === "t3" || (system === "mac" && (ade === "herdr" || ade === "amp"));

/** True when the sandbox can have the ADE. */
export const canHave = (s: SandboxView, ade: AdeId) => runsOn(s.mac ? "mac" : s.windows ? "windows" : "linux", ade);

/** The sizes the sandbox can change to. */
export const sizesFor = (state: AppState, s: SandboxView) => (s.windows ? (state.windows?.sizes ?? []) : state.sizes);

/** True while the Mac waits in line for a free one. It starts by itself, so it has no Start. */
export const waitsForMac = (s: SandboxView) => !!s.mac?.queue;

/** The end of the 24-hour minimum the Mac is in, or null: until then a stop or delete saves nothing. */
export const minimumEnd = (s: SandboxView): string | null => {
  const end = s.mac?.minimumEndsAt;
  return end && Date.parse(end) > Date.now() ? end : null;
};

export const usd = (n: number) => `$${n.toFixed(2)}`;

/** The time of day, such as "3:40 PM". */
export const clock = (iso: string) => new Date(iso).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

/** A time near now, such as "today at 3:40 PM", "tomorrow at 3:40 PM" or "on Jan 3 at 3:40 PM". */
export function when(iso: string): string {
  const at = new Date(iso);
  const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((day(at) - day(new Date())) / 86_400_000);
  const date = days === 0 ? "today" : days === 1 ? "tomorrow" : `on ${at.toLocaleDateString([], { month: "short", day: "numeric" })}`;
  return `${date} at ${clock(iso)}`;
}

/** How the Mac is paid now, for its details. */
export function billingText(m: MacView): string {
  if (m.needsBilling) return "You choose at the next start";
  if (m.billing === "perMinute") return m.minuteUsd === null ? "Per minute" : `${usd(m.minuteUsd)} a minute`;
  const rate = m.hourUsd === null ? "24-hour minimum" : `${usd(m.hourUsd)} an hour`;
  return m.minimumEndsAt ? `${rate} · minimum ends ${clock(m.minimumEndsAt)}` : rate;
}

/** What a Mac's row says of its line, its schedule or its lost place in line; null: nothing. */
export function macLine(m: MacView): string | null {
  if (m.queue) return m.queue.position === null ? "Starts by itself" : `#${m.queue.position} in line · starts by itself`;
  if (m.deletesAt) return `Deletes ${when(m.deletesAt)}`;
  if (m.stopsAt) return `Stops ${when(m.stopsAt)}`;
  if (m.queueExpired) return "No Mac came free. Start it to wait in line again.";
  return null;
}

/** The size of the offer the Mac has, for the prices of its next start. */
export const sizeOf = (offer: MacOffer | null, m: MacView) => offer?.sizes.find((z) => z.name === m.sizeName);

/** The desktop of a Mac or a Windows sandbox, in the dashboard. */
export const desktopUrl = (id: string) => `https://dashboard.instabox.sh/machines?open=${encodeURIComponent(id)}&tab=computer&mode=desktop`;

// ---- environment variables of a new Mac ----

export interface EnvRow {
  name: string;
  value: string;
}

/** The API's rule for a name. */
const ENV_NAME = /^[A-Za-z_][A-Za-z0-9_]{0,127}$/;

/**
 * The variables of a .env file's text: comments, `export` and quotes are left out. Quotes with more
 * text after them stay, and so does a name the API refuses, so that `envError` tells of it.
 */
export function parseEnv(text: string): EnvRow[] {
  const line = /^[ \t]*(?:export[ \t]+)?([^\s=#](?:[^=\r\n]*[^\s=])?)[ \t]*=[ \t]*((?:'[^']*'|"(?:\\[\s\S]|[^"\\])*")(?=[ \t]*(?:#.*)?$)|[^\r\n]*)/gm;
  return [...text.matchAll(line)].map(([, name, raw]) => {
    if (/^'[^']*'$/.test(raw)) return { name, value: raw.slice(1, -1) };
    if (raw.length > 1 && /^"[\s\S]*"$/.test(raw)) {
      const value = raw.slice(1, -1).replace(/\\([\s\S])/g, (_, c: string) => (c === "n" ? "\n" : c === "r" ? "\r" : c === "t" ? "\t" : c));
      return { name, value };
    }
    return { name, value: raw.replace(/(^|[ \t])#.*$/, "").trim() };
  });
}

/** Why the variables cannot be sent, or null. A row with nothing in it does not count. */
export function envError(rows: EnvRow[]): string | null {
  const seen = new Set<string>();
  for (const { name, value } of rows) {
    if (name === "" && value === "") continue;
    if (name === "") return "Give each variable a name.";
    if (!ENV_NAME.test(name)) return `${name} is not a valid name. Use letters, numbers and _, and do not start with a number.`;
    if (seen.has(name)) return `${name} is there twice.`;
    seen.add(name);
  }
  return null;
}

/** The variables to send. */
export const envOf = (rows: EnvRow[]): Record<string, string> => Object.fromEntries(rows.filter((r) => r.name !== "").map((r) => [r.name, r.value]));
