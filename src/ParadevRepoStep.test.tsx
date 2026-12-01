import { act, cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import fixture from "./fixtures/state.json";
import { parseRepo, updatedLabel } from "./RepoPicker";
import type { AppState, GitHubRepo, GithubView, NextStepView, RepoStepView } from "./types";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a), isTauri: () => true }));
vi.mock("./hero/HeroCube", () => ({ HeroCube: () => null }));
let emit: (s: AppState) => void = () => {};
vi.mock("@tauri-apps/api/event", () => ({
  listen: (name: string, cb: (e: { payload: unknown }) => void) => {
    if (name === "state") emit = (s) => cb({ payload: s });
    return Promise.resolve(() => {});
  },
}));

import App from "./App";

afterEach(() => {
  cleanup();
  invoke.mockReset();
  vi.restoreAllMocks();
});

/** Paradev's repo step on sandbox f (name-f), with `repo`. It came while T3 Code, the fixture's
 * pick, was picked, so it shows there. */
const step = (repo: RepoStepView | null = null): NextStepView => ({
  sandboxId: "f",
  ade: "paradev",
  alias: null,
  address: null,
  seen: null,
  kind: "addRepo",
  repo,
  cameIn: "t3",
});

const github = (status: GithubView["status"], login: string | null = null): GithubView => ({
  sandboxId: "f",
  status,
  login,
  code: status === "signing" ? "ABCD-1234" : null,
  url: status === "signing" ? "https://github.com/login/device" : null,
  copied: false,
  commitsAs: null,
  later: false,
});

const hours = (n: number) => new Date(Date.now() - n * 3_600_000).toISOString();

const REPOS: GitHubRepo[] = [
  { fullName: "InsForge/insforge-templates", private: true, fork: false, updatedAt: hours(2) },
  { fullName: "InsForge/instaADE", private: false, fork: false, updatedAt: hours(5) },
  { fullName: "octocat/Paradev", private: false, fork: true, updatedAt: hours(30) },
];

/** The app with the fixture's state, these steps and this GitHub, and `repos` (or its error)
 * as gh's list. */
function show(nextSteps: NextStepView[], gh: GithubView[], repos: GitHubRepo[] | { kind: "other"; message: string } = REPOS) {
  const state: AppState = { ...(structuredClone(fixture) as AppState), progress: null, oldApp: null, error: null, update: null, t3Switch: null, nextSteps, github: gh };
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "get_state") return Promise.resolve(state);
    if (cmd === "agent_status") return Promise.resolve(false);
    if (cmd === "github_repos") return Array.isArray(repos) ? Promise.resolve(repos) : Promise.reject(repos);
    return Promise.resolve();
  });
  render(<App />);
  return state;
}

const rowOf = (name: string) => screen.getByText(name).closest("li") as HTMLElement;
const card = (name = "Bring your repo to Paradev") => within(rowOf("name-f")).getByRole("region", { name });
const items = (el: HTMLElement) => within(el).getAllByRole("listitem").map((li) => [li.className, li.textContent]);

/** Opens the picker from the signed-in step on the row. */
async function openPicker(repos?: GitHubRepo[] | { kind: "other"; message: string }) {
  show([step()], [github("signedIn", "octocat")], repos);
  await screen.findByText("name-f");
  await userEvent.click(within(card()).getByRole("button", { name: "Choose a repo" }));
  expect(screen.getByText("Choose a repo for name-f")).toBeTruthy();
}

/** The blocks under the row of name-f, by name. */
const blocks = () => within(rowOf("name-f")).getAllByRole("region").map((r) => r.getAttribute("aria-label"));
const buttons = (el: HTMLElement) => (within(el).getAllByRole("button") as HTMLButtonElement[]).map((b) => [b.textContent, b.disabled]);

test("repo step on a new sandbox: one block signs GitHub in, then offers the picker with no second Open", async () => {
  const state = show([step()], [github("signedOut")]);
  await screen.findByText("name-f");
  // One Paradev block: GitHub's own block does not show next to it.
  expect(blocks()).toEqual(["Bring your repo to Paradev"]);
  expect(items(card())).toEqual([
    ["current", "Sign in to GitHub on this sandbox"],
    ["later", "2.Choose the repo to work on"],
  ]);
  expect(within(card()).getByText("Signing in also sets git's name and email on name-f. Then InstaADE clones your repo there and opens it in Paradev.")).toBeTruthy();
  // No repo? Open a session comes last, apart from the step's own buttons.
  expect(buttons(card())).toEqual([
    ["Later", false],
    ["Sign in to GitHub", false],
    ["No repo? Open a session", false],
  ]);
  await userEvent.click(within(card()).getByRole("button", { name: "Sign in to GitHub" }));
  expect(invoke).toHaveBeenCalledWith("github_sign_in", { id: "f" });
  // While the sign-in starts, the block's buttons wait.
  act(() => emit({ ...state, github: [github("starting")] }));
  expect(blocks()).toEqual(["Bring your repo to Paradev"]);
  expect(buttons(card()).every(([, disabled]) => disabled)).toBe(true);
  // While it waits on GitHub's page, the code and the wait show in this block, and step 1 says
  // what to do there.
  act(() => emit({ ...state, github: [github("signing")] }));
  expect(blocks()).toEqual(["Bring your repo to Paradev"]);
  expect(items(card())).toEqual([
    ["current", "In the browser, paste the code and click Authorize"],
    ["later", "2.Choose the repo to work on"],
  ]);
  expect(within(card()).getByText("ABCD-1234")).toBeTruthy();
  expect(within(card()).getByText("Waiting for GitHub…")).toBeTruthy();
  expect(buttons(card())).toEqual([
    ["Copy", false],
    ["Cancel", false],
    ["Open page again", false],
  ]);
  await userEvent.click(within(card()).getByRole("button", { name: "Open page again" }));
  expect(invoke).toHaveBeenCalledWith("github_open_page", { id: "f" });
  // Signed in: the block moves on to the picker by itself. Step 1 names the account, and no
  // GitHub block shows the account next to it.
  const signedIn = { ...github("signedIn", "octocat"), commitsAs: { name: "The Octocat", email: "583231+octocat@users.noreply.github.com" } };
  act(() => emit({ ...state, github: [signedIn] }));
  expect(blocks()).toEqual(["Bring your repo to Paradev"]);
  expect(items(card())).toEqual([
    ["done", "Signed in to GitHub as octocat"],
    ["current", "Choose the repo to work on"],
  ]);
  expect(within(card()).getByText("InstaADE clones it on name-f and opens it in Paradev.")).toBeTruthy();
  expect(buttons(card())).toEqual([
    ["Later", false],
    ["Choose a repo", false],
    ["No repo? Open a session", false],
  ]);
  expect(invoke.mock.calls.some(([cmd]) => cmd === "open_in_t3" || cmd === "connect_sandbox")).toBe(false);
  await userEvent.click(within(card()).getByRole("button", { name: "Choose a repo" }));
  expect(screen.getByText("Choose a repo for name-f")).toBeTruthy();
  expect(invoke).toHaveBeenCalledWith("github_repos", { id: "f" });
});

test("repo step: each step says what is true now, never a step done", async () => {
  const state = show([step()], []);
  await screen.findByText("name-f");
  // Nothing checked yet: the sign-in is the first step.
  expect(items(card())[0]).toEqual(["current", "Sign in to GitHub on this sandbox"]);
  // Cancel: the sign-in is offered again.
  act(() => emit({ ...state, github: [github("signing")] }));
  act(() => emit({ ...state, github: [github("stopping")] }));
  expect(items(card())[0]).toEqual(["current", "Sign in to GitHub on this sandbox"]);
  act(() => emit({ ...state, github: [github("signedIn", "octocat")] }));
  expect(items(card())[0]).toEqual(["done", "Signed in to GitHub as octocat"]);
  // Nothing asks for git's name and email once GitHub set them, nor for another Open.
  expect(within(rowOf("name-f")).queryByText(/user\.name|Open in Paradev again/)).toBeNull();
  // A login gh does not name.
  act(() => emit({ ...state, github: [github("signedIn")] }));
  expect(items(card())[0]).toEqual(["done", "Signed in to GitHub"]);
});

test("repo step: No repo? Open a session opens the sandbox's session, with or without GitHub, and the block stays", async () => {
  for (const gh of [github("signedOut"), github("signedIn", "octocat")]) {
    show([step()], [gh]);
    await screen.findByText("name-f");
    await userEvent.click(within(card()).getByRole("button", { name: "No repo? Open a session" }));
    expect(invoke.mock.calls.filter(([cmd]) => cmd === "open_session")).toEqual([["open_session", { id: "f" }]]);
    expect(card()).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    cleanup();
    invoke.mockReset();
  }
});

test("repo step: a session that cannot be made says why in red, and the block stays", async () => {
  const message = "Paradev needs git's name and email on name-f for a session. Click Sign in to GitHub first. It sets them.";
  show([step()], [github("signedOut")]);
  const base = invoke.getMockImplementation()!;
  invoke.mockImplementation((cmd: string, args: unknown) => (cmd === "open_session" ? Promise.reject({ kind: "other", message }) : base(cmd, args)));
  await screen.findByText("name-f");
  await userEvent.click(within(card()).getByRole("button", { name: "No repo? Open a session" }));
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toBe(message);
  expect(alert.className).toContain("danger");
  expect(within(card()).getByRole("button", { name: "Sign in to GitHub" })).toBeTruthy();
});

test("repo step: Later takes it off as Done does", async () => {
  show([step()], [github("signedOut")]);
  await screen.findByText("name-f");
  await userEvent.click(within(card()).getByRole("button", { name: "Later" }));
  expect(invoke).toHaveBeenCalledWith("dismiss_next_step", { id: "f", ade: "paradev" });
});

test("repo step: GitHub signed in, it names the account and offers the picker", async () => {
  show([step()], [github("signedIn", "octocat")]);
  await screen.findByText("name-f");
  const c = card();
  expect(items(c)).toEqual([
    ["done", "Signed in to GitHub as octocat"],
    ["current", "Choose the repo to work on"],
  ]);
  expect(within(c).getAllByRole("button").map((b) => b.textContent)).toEqual(["Later", "Choose a repo", "No repo? Open a session"]);
  await userEvent.click(within(c).getByRole("button", { name: "Choose a repo" }));
  expect(screen.getByText("Choose a repo for name-f")).toBeTruthy();
  expect(invoke).toHaveBeenCalledWith("github_repos", { id: "f" });
});

test("repo step: while it clones, it shows the repo, a bar with no end and Cancel", async () => {
  const signedIn = { ...github("signedIn", "octocat"), commitsAs: { name: "The Octocat", email: "583231+octocat@users.noreply.github.com" } };
  show([step({ fullName: "octocat/Hello-World", status: "cloning", error: null })], [signedIn]);
  await screen.findByText("name-f");
  // Still the one Paradev block: no GitHub block next to it.
  expect(blocks()).toEqual(["Bring your repo to Paradev"]);
  const c = card();
  expect(items(c)).toEqual([
    ["done", "Signed in to GitHub as octocat"],
    ["done", "Chose octocat/Hello-World"],
    ["current", "Cloning on name-f…"],
  ]);
  const bar = within(c).getByRole("progressbar", { name: "Cloning octocat/Hello-World" });
  // The CLI gives no percentage.
  expect(bar.getAttribute("aria-valuenow")).toBeNull();
  expect(bar.className).toBe("bar indeterminate");
  expect(within(c).getByText("Paradev opens it when it is ready.")).toBeTruthy();
  expect(within(c).getAllByRole("button").map((b) => b.textContent)).toEqual(["Cancel"]);
  await userEvent.click(within(c).getByRole("button", { name: "Cancel" }));
  expect(invoke).toHaveBeenCalledWith("cancel_repo", { id: "f" });
});

test("repo step: once Paradev opened the repo, it is green until Done, and can choose another", async () => {
  show([step({ fullName: "octocat/Hello-World", status: "ready", error: null })], [github("signedIn", "octocat")]);
  await screen.findByText("name-f");
  const c = card("Hello-World is ready in Paradev");
  expect(c.className).toContain("ok-card");
  expect(items(c)).toEqual([
    ["done", "Signed in to GitHub as octocat"],
    ["done", "Chose octocat/Hello-World"],
    ["done", "Cloned on name-f"],
  ]);
  expect(within(c).getByText("Paradev opened it on name-f. Write your first prompt there.")).toBeTruthy();
  expect(within(c).getAllByRole("button").map((b) => b.textContent)).toEqual(["Choose another repo", "Done"]);
  await userEvent.click(within(c).getByRole("button", { name: "Done" }));
  expect(invoke).toHaveBeenCalledWith("dismiss_next_step", { id: "f", ade: "paradev" });
  await userEvent.click(within(c).getByRole("button", { name: "Choose another repo" }));
  expect(screen.getByText("Choose a repo for name-f")).toBeTruthy();
});

test("repo step: a failure shows in red, and the choice stays", async () => {
  const message = "/data/home/Hello-World on name-f is not a clone of octocat/Hello-World, so InstaADE cloned nothing. Move or rename it, then choose the repo again.";
  show([step({ fullName: "octocat/Hello-World", status: "failed", error: { kind: "other", message } })], [github("signedIn", "octocat")]);
  await screen.findByText("name-f");
  const c = card();
  expect(within(c).getByRole("alert").textContent).toBe(message);
  expect(items(c)[1]).toEqual(["current", "Choose the repo to work on"]);
  expect(within(c).getByRole("button", { name: "Choose a repo" })).toBeTruthy();
});

test("repo step: with no GitHub CLI on the sandbox, it goes straight to the picker", async () => {
  show([step()], [github("missing")]);
  await screen.findByText("name-f");
  expect(items(card())).toEqual([["current", "Choose the repo to work on"]]);
  // There is nothing to sign in, so no Sign in to GitHub.
  expect(buttons(card())).toEqual([
    ["Later", false],
    ["Choose a repo", false],
    ["No repo? Open a session", false],
  ]);
});

test("repo step: a session error names only a button the block shows", async () => {
  // The back end's words for a sandbox whose git has no name or email, by what the block offers.
  const cases: [GithubView, string, string | null][] = [
    [github("signedOut"), "Click Sign in to GitHub first. It sets them.", "Sign in to GitHub"],
    [github("missing"), "name-f has no GitHub CLI to set them. Set git's user.name and user.email there, then try again.", null],
    [github("signedIn", "octocat"), "Set git's user.name and user.email there, then try again.", null],
  ];
  for (const [gh, fix, named] of cases) {
    const message = `Paradev needs git's name and email on name-f for a session. ${fix}`;
    show([step()], [gh]);
    const base = invoke.getMockImplementation()!;
    invoke.mockImplementation((cmd: string, args: unknown) => (cmd === "open_session" ? Promise.reject({ kind: "other", message }) : base(cmd, args)));
    await screen.findByText("name-f");
    await userEvent.click(within(card()).getByRole("button", { name: "No repo? Open a session" }));
    expect((await screen.findByRole("alert")).textContent).toBe(message);
    const shown = buttons(card()).map(([label]) => label);
    if (named) expect(shown, gh.status).toContain(named);
    expect(message.includes("Sign in to GitHub"), gh.status).toBe(shown.includes("Sign in to GitHub"));
    cleanup();
    invoke.mockReset();
  }
});

test("picker: lists gh's repos with when they changed and a Private or Fork tag", async () => {
  await openPicker();
  expect(screen.getByText("Repos you can open as octocat on GitHub. InstaADE clones the one you pick into /data/home.")).toBeTruthy();
  const list = await screen.findByRole("listbox", { name: "Your GitHub repos" });
  const rows = within(list).getAllByRole("option");
  expect(rows.map((r) => r.textContent)).toEqual([
    "InsForge/insforge-templatesUpdated 2 hours agoPrivate",
    "InsForge/instaADEUpdated 5 hours ago",
    "octocat/ParadevUpdated yesterdayFork",
  ]);
  expect(screen.getByText("Not listed? Paste a repo URL in the search box.")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
});

/** Eight repos: more than the list shows at once. */
const MANY: GitHubRepo[] = Array.from({ length: 8 }, (_, i) => ({
  fullName: `octocat/repo-${i + 1}`,
  private: i % 3 === 0,
  fork: i % 3 === 1,
  updatedAt: hours(i + 1),
}));

test("picker: each row shows GitHub's mark alone, at one size, in the row's text color", async () => {
  await openPicker(MANY);
  const rows = within(await screen.findByRole("listbox")).getAllByRole("option");
  expect(rows).toHaveLength(8);
  for (const row of rows) {
    // No tile behind it: the mark is the row's first child.
    expect(row.querySelector(".ade-logo")).toBeNull();
    const mark = row.firstElementChild as SVGElement;
    expect(row.className).toBe("ade-item repo-item");
    expect(mark.getAttribute("class")).toBe("github-mark");
    expect([mark.getAttribute("width"), mark.getAttribute("height"), mark.getAttribute("fill")]).toEqual(["16", "16", "currentColor"]);
  }
});

test("picker: only the rows scroll, four at a time, under the search box and the label", async () => {
  await openPicker(MANY);
  const list = await screen.findByRole("listbox", { name: "Your GitHub repos" });
  // styles.css caps .repo-rows at four rows and scrolls it (vitest loads no CSS: checked in the
  // browser preview at the popover's size).
  expect(list.className).toBe("repo-rows");
  // The label and the search box stay out of the part that scrolls.
  const label = screen.getByText("Recently updated");
  expect(list.contains(label)).toBe(false);
  expect(label.nextElementSibling).toBe(list);
  expect(list.contains(screen.getByRole("searchbox"))).toBe(false);
  // A pasted repo's group is the same: its label stays out of the list.
  await userEvent.type(screen.getByRole("searchbox"), "octocat/not-listed");
  expect(screen.getByRole("listbox").contains(screen.getByText("Not in your list"))).toBe(false);
});

test("picker: arrow keys move from the search box through the rows, each scrolled into view", async () => {
  const original = Element.prototype.scrollIntoView;
  const scroll = vi.fn();
  Element.prototype.scrollIntoView = scroll;
  try {
    await openPicker(MANY);
    const rows = within(await screen.findByRole("listbox")).getAllByRole("option");
    const box = screen.getByRole("searchbox", { name: "Search your repos" });
    box.focus();
    await userEvent.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(rows[0]);
    await userEvent.keyboard("{ArrowDown}{ArrowDown}{ArrowDown}{ArrowDown}{ArrowDown}");
    expect(document.activeElement).toBe(rows[5]);
    expect(scroll.mock.contexts.at(-1)).toBe(rows[5]);
    expect(scroll).toHaveBeenLastCalledWith({ block: "nearest" });
    await userEvent.keyboard("{End}");
    expect(document.activeElement).toBe(rows[7]);
    // The last row stays the last.
    await userEvent.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(rows[7]);
    await userEvent.keyboard("{Home}");
    expect(document.activeElement).toBe(rows[0]);
    // Up from the first row goes back to the search box, with what it holds.
    await userEvent.keyboard("{ArrowUp}");
    expect(document.activeElement).toBe(box);
    // Enter on a row picks it, as a click does.
    await userEvent.keyboard("{ArrowDown}{ArrowDown}{Enter}");
    expect(invoke).toHaveBeenCalledWith("open_repo", { id: "f", repo: "octocat/repo-2" });
  } finally {
    Element.prototype.scrollIntoView = original;
  }
});

test("picker: the search box filters the list", async () => {
  await openPicker();
  await screen.findByRole("listbox");
  await userEvent.type(screen.getByRole("searchbox", { name: "Search your repos" }), "insta");
  expect(within(screen.getByRole("listbox")).getAllByRole("option").map((r) => r.textContent)).toEqual(["InsForge/instaADEUpdated 5 hours ago"]);
  await userEvent.clear(screen.getByRole("searchbox"));
  await userEvent.type(screen.getByRole("searchbox"), "nothing-like-it");
  expect(screen.queryByRole("listbox")).toBeNull();
  expect(screen.getByText("No repo matches nothing-like-it.")).toBeTruthy();
});

test("picker: a click clones the repo at once, back where the step shows it", async () => {
  await openPicker();
  const list = await screen.findByRole("listbox");
  await userEvent.click(within(list).getByRole("option", { name: /InsForge\/instaADE/ }));
  expect(invoke).toHaveBeenCalledWith("open_repo", { id: "f", repo: "InsForge/instaADE" });
  expect(screen.queryByText("Choose a repo for name-f")).toBeNull();
  expect(card()).toBeTruthy();
});

test("picker: a pasted GitHub URL or owner/repo not in the list is one row to clone", async () => {
  await openPicker();
  await screen.findByRole("listbox");
  const box = screen.getByRole("searchbox", { name: "Search your repos" });
  // A URL of a listed repo, in another case, shows that row with its tag.
  await userEvent.type(box, "https://github.com/insforge/INSFORGE-templates.git");
  expect(within(screen.getByRole("listbox")).getAllByRole("option").map((r) => r.textContent)).toEqual([
    "InsForge/insforge-templatesUpdated 2 hours agoPrivate",
  ]);
  for (const text of ["https://github.com/octocat/Hello-World", "https://github.com/octocat/Hello-World.git", "https://github.com/octocat/Hello-World/", " octocat/Hello-World "]) {
    await userEvent.clear(box);
    await userEvent.type(box, text);
    const list = screen.getByRole("listbox");
    expect(screen.getByText("Not in your list")).toBeTruthy();
    expect(within(list).getAllByRole("option").map((r) => r.textContent)).toEqual(["octocat/Hello-WorldClone it from GitHub"]);
    expect(screen.queryByRole("alert")).toBeNull();
  }
  await userEvent.click(within(screen.getByRole("listbox")).getByRole("option"));
  expect(invoke).toHaveBeenCalledWith("open_repo", { id: "f", repo: "octocat/Hello-World" });
});

test("picker: an address InstaADE does not clone says so in red and offers nothing", async () => {
  await openPicker();
  await screen.findByRole("listbox");
  const box = screen.getByRole("searchbox", { name: "Search your repos" });
  for (const text of [
    "git@github.com:octocat/Hello-World.git",
    "ssh://git@github.com/octocat/Hello-World.git",
    "https://gitlab.com/octocat/Hello-World",
    "http://github.com/octocat/Hello-World",
    "ext::sh -c touch% /tmp/x",
    "file:///data/home/x",
    "github.com/octocat/Hello-World",
    "octocat/Hello-World.git",
    "https://github.com/octocat/Hello-World/tree/main",
  ]) {
    await userEvent.clear(box);
    await userEvent.type(box, text);
    expect(screen.getByRole("alert").textContent).toBe("InstaADE clones only GitHub repos. Paste https://github.com/owner/repo, or type owner/repo.");
    expect(screen.queryByRole("option")).toBeNull();
    // What the user typed stays as it is.
    expect((box as HTMLInputElement).value).toBe(text);
  }
  expect(invoke).not.toHaveBeenCalledWith("open_repo", expect.anything());
});

test("picker: any repo reference it refuses is red, never a neutral no-match, and a plain word still searches", async () => {
  await openPicker();
  await screen.findByRole("listbox");
  const box = screen.getByRole("searchbox", { name: "Search your repos" });
  const refusal = "InstaADE clones only GitHub repos. Paste https://github.com/owner/repo, or type owner/repo.";
  for (const text of [
    // Something after the repo, a space in it, another host.
    "octocat/Hello-World/tree/main",
    "owner/re po",
    "https://gitlab.com/o/r",
    // Half typed, or one part missing or too many.
    "InsForge/",
    "/instaADE",
    "a/b/c",
    "octocat/Hello-World/ x",
    // A name GitHub would not have.
    "-x/repo",
    "owner/..",
    // Addresses without a slash.
    "ext::sh -c touch%",
    "user@host",
    "github.com",
    "Hello-World.git",
    "C:\\repo",
  ]) {
    await userEvent.clear(box);
    await userEvent.type(box, text);
    expect(screen.getByRole("alert").textContent, text).toBe(refusal);
    expect(screen.queryByRole("option"), text).toBeNull();
    expect(screen.queryByText(/^No repo matches/), text).toBeNull();
    expect((box as HTMLInputElement).value).toBe(text);
  }
  // A word without a slash is a search: it filters, or matches nothing, with no red line.
  await userEvent.clear(box);
  await userEvent.type(box, "insta");
  expect(screen.queryByRole("alert")).toBeNull();
  expect(within(screen.getByRole("listbox")).getAllByRole("option").map((r) => r.textContent)).toEqual(["InsForge/instaADEUpdated 5 hours ago"]);
  await userEvent.clear(box);
  await userEvent.type(box, "httpie");
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getByText("No repo matches httpie.")).toBeTruthy();
  expect(invoke).not.toHaveBeenCalledWith("open_repo", expect.anything());
});

test("picker: a list that fails says why in red, and a pasted URL still works", async () => {
  const message = "GitHub is not signed in on name-f. Go back and click Sign in to GitHub.";
  await openPicker({ kind: "other", message });
  expect((await screen.findByRole("alert")).textContent).toBe(message);
  expect(screen.queryByRole("listbox")).toBeNull();
  await userEvent.type(screen.getByRole("searchbox"), "octocat/Hello-World");
  await userEvent.click(within(screen.getByRole("listbox")).getByRole("option"));
  expect(invoke).toHaveBeenCalledWith("open_repo", { id: "f", repo: "octocat/Hello-World" });
});

test("picker: Back goes to where it was opened, the details or the list", async () => {
  show([step()], [github("signedIn", "octocat")]);
  await screen.findByText("name-f");
  await userEvent.click(screen.getByText("name-f"));
  const details = screen.getByRole("region", { name: "Bring your repo to Paradev" });
  await userEvent.click(within(details).getByRole("button", { name: "Choose a repo" }));
  expect(screen.getByText("Choose a repo for name-f")).toBeTruthy();
  await userEvent.click(screen.getByRole("button", { name: "Back to sandboxes" }));
  // The details of name-f again: its header names it.
  expect(screen.getByText("name-f", { selector: ".top-title" })).toBeTruthy();
  await userEvent.click(screen.getByRole("button", { name: "Back to sandboxes" }));
  await userEvent.click(within(card()).getByRole("button", { name: "Choose a repo" }));
  await userEvent.click(screen.getByRole("button", { name: "Back to sandboxes" }));
  expect(card()).toBeTruthy();
});

test("picker: names are taken only in GitHub's own form, as the Rust side takes them", () => {
  const ok: [string, string][] = [
    ["InsForge/instaADE", "InsForge/instaADE"],
    ["https://github.com/InsForge/instaADE", "InsForge/instaADE"],
    ["https://github.com/InsForge/instaADE.git", "InsForge/instaADE"],
    ["https://github.com/InsForge/instaADE/", "InsForge/instaADE"],
    ["octocat/.github", "octocat/.github"],
  ];
  for (const [text, want] of ok) expect(parseRepo(text)).toBe(want);
  for (const text of [
    "",
    "InsForge",
    "InsForge/",
    "-x/repo",
    "owner/-repo",
    "owner/..",
    "owner/repo.git",
    "owner/re po",
    "owner/re$po",
    "https://www.github.com/a/b",
    "https://github.com:443/a/b",
    "https://user@github.com/a/b",
    "https://github.com/a/b?x=1",
    "https://github.com/a/b#x",
    `${"a".repeat(40)}/b`,
    `a/${"b".repeat(101)}`,
  ]) {
    expect(parseRepo(text)).toBeNull();
  }
});

test("picker: when a repo changed reads as a short phrase", () => {
  const now = Date.parse("2026-11-30T12:00:00Z");
  const at = (minutes: number) => new Date(now - minutes * 60_000).toISOString();
  expect(updatedLabel(at(0), now)).toBe("Updated just now");
  expect(updatedLabel(at(1), now)).toBe("Updated 1 minute ago");
  expect(updatedLabel(at(59), now)).toBe("Updated 59 minutes ago");
  expect(updatedLabel(at(120), now)).toBe("Updated 2 hours ago");
  expect(updatedLabel(at(25 * 60), now)).toBe("Updated yesterday");
  expect(updatedLabel(at(3 * 24 * 60), now)).toBe("Updated 3 days ago");
  expect(updatedLabel(at(65 * 24 * 60), now)).toBe("Updated 2 months ago");
  expect(updatedLabel(at(800 * 24 * 60), now)).toBe("Updated 2 years ago");
  expect(updatedLabel("not a time", now)).toBe("");
});
