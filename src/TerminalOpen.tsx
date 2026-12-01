import { openAdeInTerminal } from "./api";
import { adeName, terminalApp } from "./ades";
import type { Run } from "./common";
import { Terminal } from "./icons";
import type { AdeId, AppState } from "./types";

/** Opens a terminal ADE (Herdr) on the sandbox in the terminal, next to its Open, while the
 * ADE's own app (Herdr Desktop) is here, verified or not: for a user who prefers the terminal,
 * or whose app failed, including its check, which every such error tells them to click.
 * Nothing when Open uses the terminal already. Like Open, it holds the popover. */
export default function TerminalOpen({ state, id, ade, disabled, run }: { state: AppState; id: string; ade: AdeId; disabled: boolean; run: Run }) {
  if (!terminalApp(state, ade)) return null;
  const label = `Open ${adeName(state, ade)} in Terminal`;
  return (
    <button className="btn sm" title={label} aria-label={label} disabled={disabled} onClick={() => void run(() => openAdeInTerminal(id, ade))}>
      <Terminal />
      Terminal
    </button>
  );
}
