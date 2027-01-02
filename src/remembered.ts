import type { Agent } from "./api";
import { read, write } from "./mode";
import type { AppState } from "./types";

// What the app last found on a sandbox, kept on this computer. Each check is a command on the
// sandbox, which takes a second or more, so the last answer shows until the new one is in. Only
// what was there is kept: a thing not found shows as it does before any check.

type Thing = Agent | "github" | "t3";

const key = (id: string, thing: Thing) => `instabox.found.${id}.${thing}`;

/** What `thing` was on sandbox `id` when last found, such as GitHub's login; null: not found. */
export const recall = (id: string, thing: Thing) => read(key(id, thing));

/** Keeps what a check of `thing` found; null: it is not there. */
export const remember = (id: string, thing: Thing, found: string | null) => write(key(id, thing), found);

/** Keeps what `state` says of GitHub and the user's own T3, and fills in that T3 as last found on
 * each sandbox not looked at in this run. */
export function withRemembered(state: AppState): AppState {
  for (const g of state.github) remember(g.sandboxId, "github", g.status === "signedIn" ? (g.login ?? "") : null);
  const sandboxes = state.sandboxes.map((s) => {
    if (s.ownT3 === null) return { ...s, ownT3: recall(s.id, "t3") !== null };
    remember(s.id, "t3", s.ownT3 ? "" : null);
    return s;
  });
  return { ...state, sandboxes };
}
