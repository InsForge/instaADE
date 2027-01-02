import { adeLogoUrl } from "./hero/ade-logo";
import { MarkTile } from "./icons";
import type { AdeId, AppState, AppView, NextStepView, SandboxView } from "./types";

/** What the popover is for: plain Instabox (sandboxes only) or opening sandboxes in an ADE. */
export type Mode = "instabox" | AdeId;

/** An ADE the switcher lists but the app does not support yet. */
export type SoonId = never;

/** The ADEs the switcher shows as coming soon, after the ones the app supports. None now:
 * Orca and Paradev, the last ones listed, are supported. */
export const COMING_SOON: { id: SoonId; name: string }[] = [];

/** The mark of an ADE (its logo on a tile), or the instabox mark for plain Instabox. */
export function AdeBadge({ id, size = 20 }: { id: Mode | SoonId; size?: number }) {
  if (id === "instabox") return <MarkTile size={size} />;
  const logo = adeLogoUrl(id);
  return (
    <span className="ade-logo" data-ade={id} aria-hidden="true" style={{ width: size, height: size }}>
      {logo && <img src={logo} alt="" />}
    </span>
  );
}

const NAMES: Record<AdeId, string> = { t3: "T3 Code", cmux: "cmux", orca: "Orca", paradev: "Paradev", paseo: "Paseo", herdr: "Herdr", amp: "Amp", rex: "Rex" };

/** The desktop app's name, such as "T3 Code". */
export const adeName = (state: AppState, id: AdeId) => state.ades.find((a) => a.id === id)?.name ?? NAMES[id];

/** The ADE's desktop app on this computer, if it runs here. */
export const localAde = (state: AppState, id: AdeId) => state.ades.find((a) => a.id === id);

/** Plain InstaBox, as the switcher and the first-run picker name it. */
export const NO_ADE = "No ADE";

/** The line under No ADE in the switcher's menu and the picker. */
export const NO_ADE_LINE = "Sandboxes only, with SSH";

/** The name of a mode, for the switcher and the picker. */
export const modeName = (state: AppState, mode: Mode) => (mode === "instabox" ? NO_ADE : adeName(state, mode));

/** True when the ADE is set up on the sandbox (its mark lists it). */
export const hasAde = (s: SandboxView, id: AdeId) => s.ades.includes(id);

/** What the app says of a T3 the user runs on the sandbox themselves (`SandboxView.ownT3`). */
export const OWN_T3 = "connected through T3 Connect";

/** A next step shows while the switcher picks its ADE, or the pick it came in, such as cmux or
 * No ADE for an Open in Orca from a sandbox's details. Another pick hides it, but it stays:
 * picking either again shows it as it is, and only Done takes it off. */
export const stepShows = (step: NextStepView, mode: Mode) => mode === step.ade || mode === (step.cameIn ?? "instabox");

/** T3 pairs with a server it installs, and keeps its version in step; cmux opens a link; Orca
 * connects an SSH host InstaADE writes; Paradev runs the sandbox as a host it sets up; Paseo
 * connects to a daemon InstaADE runs, and Rex to a server InstaADE installs, each through an
 * SSH host the user adds once; Herdr and Amp run on the sandbox, in a terminal. */
export const pairs = (id: AdeId) => id === "t3";

/** Herdr and Amp run on the sandbox and open in a terminal over SSH: this computer needs only
 * the OpenSSH client, which the back end reports as the ADE's version. */
export const inTerminal = (id: AdeId) => id === "herdr" || id === "amp";

/** The ADE's own app on this computer (Herdr Desktop), verified or not; null when Open uses the
 * terminal. While it is here, Open goes to it, or fails with the reason when it is not verified,
 * so the terminal must stay one click away in both cases. */
export const terminalApp = (state: AppState, id: AdeId): AppView | null => localAde(state, id)?.app ?? null;

/** True when the ADE's app is on this computer, so it can open sandboxes here. */
export const onThisComputer = (state: AppState, id: AdeId) => localAde(state, id)?.version != null;

/** True when this computer can open sandbox `s` in `id` now: the app is here, the sandbox has
 * the ADE, and a pairing ADE was paired from here. */
export const connectedHere = (state: AppState, s: SandboxView, id: AdeId) =>
  onThisComputer(state, id) && hasAde(s, id) && (!pairs(id) || s.connected);

/** The line under a row that has the ADE. */
export function readyText(state: AppState, s: SandboxView, id: AdeId): string {
  if (id === "t3") return s.t3Version ? `T3 Code ${s.t3Version}` : "T3 Code";
  return `Ready for ${adeName(state, id)}`;
}
