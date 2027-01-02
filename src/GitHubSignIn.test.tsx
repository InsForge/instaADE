import { act, cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import fixture from "./fixtures/state.json";
import { modeKey } from "./mode";
import type { AppState, GithubView, SandboxView } from "./types";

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
  localStorage.clear();
  vi.restoreAllMocks();
});

const box: SandboxView = { ...(fixture.sandboxes[0] as SandboxView), id: "a", name: "dev-1", state: "running" };
const signedOut: GithubView = { sandboxId: "a", status: "signedOut", login: null, code: null, url: null, copied: false, commitsAs: null, later: false };
const signing: GithubView = { ...signedOut, status: "signing", code: "4F2A-91BC", url: "https://github.com/login/device", copied: true };
const signedIn: GithubView = {
  ...signedOut,
  status: "signedIn",
  login: "octocat",
  commitsAs: { name: "The Octocat", email: "583231+octocat@users.noreply.github.com" },
};

function show(github: GithubView[], sandbox: Partial<SandboxView> = {}) {
  const state: AppState = {
    ...(structuredClone(fixture) as AppState),
    progress: null,
    oldApp: null,
    error: null,
    update: null,
    t3Switch: null,
    nextSteps: [],
    sandboxes: [{ ...box, ...sandbox }],
    github,
  };
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "get_state") return Promise.resolve(state);
    if (cmd === "agent_status") return Promise.resolve(false);
    return Promise.resolve();
  });
  render(<App />);
  return state;
}

const rowOf = (name: string) => screen.getByText(name).closest("li") as HTMLElement;
const block = (name = "Sign in to GitHub on dev-1") => screen.queryByRole("region", { name });
const calls = (cmd: string) => invoke.mock.calls.filter(([c]) => c === cmd).map(([, a]) => a);

/** The details' GitHub section. */
async function details() {
  await userEvent.click(screen.getByText("dev-1"));
  const heading = screen.getByRole("heading", { name: "GitHub" });
  return within(heading.closest("section") as HTMLElement);
}

test("github: a running sandbox signed out gets the steps under its row and atop its details", async () => {
  show([signedOut]);
  await screen.findByText("dev-1");
  const offer = within(rowOf("dev-1")).getByRole("region", { name: "Sign in to GitHub on dev-1" });
  expect(within(offer).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
    "Click Sign in to GitHub",
    "In the browser, paste the code and click Authorize",
  ]);
  expect(within(offer).getByText("So git can clone and push your private repos.")).toBeTruthy();
  expect(within(offer).getAllByRole("button").map((b) => b.textContent)).toEqual(["Later", "Sign in to GitHub"]);
  // A click on it is not a click on the row.
  await userEvent.click(within(offer).getByText("So git can clone and push your private repos."));
  expect(screen.queryByRole("heading", { name: "GitHub" })).toBeNull();
  await userEvent.click(within(offer).getByRole("button", { name: "Sign in to GitHub" }));
  expect(calls("github_sign_in")).toEqual([{ id: "a" }]);

  const section = await details();
  // At the top of the details, ahead of Power.
  const top = screen.getByRole("region", { name: "Sign in to GitHub on dev-1" });
  expect(top.compareDocumentPosition(screen.getByRole("heading", { name: "Power" })) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(section.getByText("For git clone and push")).toBeTruthy();
  await userEvent.click(section.getByRole("button", { name: "Sign in" }));
  expect(calls("github_sign_in")).toEqual([{ id: "a" }, { id: "a" }]);
  // Opening the details checks once, and only then.
  expect(calls("github_status")).toEqual([{ id: "a" }]);
});

test("github: the section shows the account last found until the check is in", async () => {
  const signedIn = { ...signedOut, status: "signedIn", login: "alex-gh" } as const;
  // The list alone keeps it.
  show([signedIn]);
  await screen.findByText("dev-1");
  // The next launch, before its check is in, then signed out since.
  cleanup();
  const state = show([]);
  const answer = invoke.getMockImplementation()!;
  invoke.mockImplementation((cmd: string) => (cmd === "github_status" ? new Promise(() => {}) : answer(cmd)));
  await screen.findByText("dev-1");
  const section = await details();
  expect(section.getByText("alex-gh")).toBeTruthy();
  expect(section.getByText("Signed in")).toBeTruthy();
  act(() => emit({ ...state, github: [signedOut] }));
  expect(section.queryByText("alex-gh")).toBeNull();
  expect(section.getByRole("button", { name: "Sign in" })).toBeTruthy();
  // Nothing kept now: the section says that it checks.
  act(() => emit({ ...state, github: [] }));
  expect(section.getByText("Checking…")).toBeTruthy();
});

test("github: a check that fails offers Check again, not Sign in", async () => {
  show([]);
  const answer = invoke.getMockImplementation()!;
  invoke.mockImplementation((cmd: string) => (cmd === "github_status" ? Promise.reject({ kind: "timeout", message: "No answer" }) : answer(cmd)));
  await screen.findByText("dev-1");
  const section = await details();
  const again = await section.findByRole("button", { name: "Check again" });
  expect(section.queryByRole("button", { name: "Sign in" })).toBeNull();
  invoke.mockImplementation(answer);
  await userEvent.click(again);
  expect(await section.findByRole("button", { name: "Sign in" })).toBeTruthy();
});

test("github: the GitHub section comes right after Agents", async () => {
  show([]);
  await screen.findByText("dev-1");
  await details();
  const labels = screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent);
  expect(labels.slice(labels.indexOf("Agents"), labels.indexOf("Agents") + 3)).toEqual(["Agents", "GitHub", "SSH"]);
});

test("github: Later hides the steps for good, and the details keep Sign in", async () => {
  const state = show([signedOut]);
  await screen.findByText("dev-1");
  await userEvent.click(within(rowOf("dev-1")).getByRole("button", { name: "Later" }));
  expect(calls("github_later")).toEqual([{ id: "a" }]);
  act(() => emit({ ...state, github: [{ ...signedOut, later: true }] }));
  expect(block()).toBeNull();
  const section = await details();
  expect(block()).toBeNull();
  expect((section.getByRole("button", { name: "Sign in" }) as HTMLButtonElement).disabled).toBe(false);
  // A sign-in started there shows its code at the top all the same.
  act(() => emit({ ...state, github: [{ ...signing, later: true }] }));
  expect(block()).toBeTruthy();
});

test("github: nothing is offered on a sandbox that sleeps, or before a check says signed out", async () => {
  const state = show([signedOut], { state: "paused" });
  await screen.findByText("dev-1");
  expect(block()).toBeNull();
  const section = await details();
  expect(block()).toBeNull();
  expect((section.getByRole("button", { name: "Sign in" }) as HTMLButtonElement).disabled).toBe(true);
  // A sleeping sandbox is not checked.
  expect(calls("github_status")).toEqual([]);
  // Not checked yet: no block, and the row offers Sign in.
  act(() => emit({ ...state, github: [] }));
  expect(block()).toBeNull();
});

test("github: without the GitHub CLI there is no block, and the row says so with no button", async () => {
  show([{ ...signedOut, status: "missing" }]);
  await screen.findByText("dev-1");
  expect(block()).toBeNull();
  const section = await details();
  expect(section.getByText("GitHub CLI is not installed")).toBeTruthy();
  expect(section.queryByRole("button")).toBeNull();
});

test("github: while it signs in, step 1 is ticked and the code waits with Copied, Cancel and Open page again", async () => {
  show([signing]);
  await screen.findByText("dev-1");
  const b = within(block()!);
  const items = b.getAllByRole("listitem");
  expect(items[0].getAttribute("aria-label")).toBe("Done: Click Sign in to GitHub");
  expect(items[1].getAttribute("aria-current")).toBe("step");
  expect(items[1].textContent).toBe("In the browser, paste the code and click Authorize");
  expect(b.getByText("Your code")).toBeTruthy();
  expect(b.getByText("4F2A-91BC")).toBeTruthy();
  expect(b.getByRole("button", { name: "Copied" }).textContent).toBe("Copied");
  expect(b.getByText("GitHub's sign-in page is open in your browser. The code is on your clipboard.")).toBeTruthy();
  expect(b.getByText("Waiting for GitHub…")).toBeTruthy();
  await userEvent.click(b.getByRole("button", { name: "Open page again" }));
  expect(calls("github_open_page")).toEqual([{ id: "a" }]);
  await userEvent.click(b.getByRole("button", { name: "Cancel" }));
  expect(calls("github_cancel")).toEqual([{ id: "a" }]);
  // The details' Sign in waits too.
  const section = await details();
  expect((section.getByRole("button", { name: "Sign in" }) as HTMLButtonElement).disabled).toBe(true);
});

test("github: while a sign-in starts, or stops after Cancel, the steps show and Sign in waits", async () => {
  const state = show([{ ...signedOut, status: "starting" }]);
  await screen.findByText("dev-1");
  const buttons = () => within(block()!).getAllByRole("button") as HTMLButtonElement[];
  expect(buttons().map((b) => [b.textContent, b.disabled])).toEqual([
    ["Later", true],
    ["Sign in to GitHub", true],
  ]);
  act(() => emit({ ...state, github: [{ ...signedOut, status: "stopping", later: true }] }));
  expect(buttons().every((b) => b.disabled)).toBe(true);
  const section = await details();
  expect((section.getByRole("button", { name: "Sign in" }) as HTMLButtonElement).disabled).toBe(true);
  act(() => emit({ ...state, github: [signedOut] }));
  expect((section.getByRole("button", { name: "Sign in" }) as HTMLButtonElement).disabled).toBe(false);
});

test("github: Copy copies the code when the app could not, and says why when it cannot", async () => {
  const user = userEvent.setup();
  show([{ ...signing, copied: false }]);
  const b = within(await screen.findByRole("region", { name: "Sign in to GitHub on dev-1" }));
  expect(b.getByText("GitHub's sign-in page is open in your browser.")).toBeTruthy();
  await user.click(b.getByRole("button", { name: "Copy code" }));
  expect(await b.findByRole("button", { name: "Copied" })).toBeTruthy();
  expect(await navigator.clipboard.readText()).toBe("4F2A-91BC");
  expect(b.getByText("GitHub's sign-in page is open in your browser. The code is on your clipboard.")).toBeTruthy();
  vi.spyOn(navigator.clipboard, "writeText").mockRejectedValue(new Error("Clipboard access was denied"));
  await user.click(b.getByRole("button", { name: "Copied" }));
  const alert = await b.findByRole("alert");
  expect(alert.textContent).toBe("Clipboard access was denied");
  expect(alert.className).toBe("small red");
  expect(b.getByRole("button", { name: "Copy code" })).toBeTruthy();
});

test("github: signed in, the green block names the account and the commit identity until Done", async () => {
  const state = show([signedIn]);
  await screen.findByText("dev-1");
  const done = screen.getByRole("region", { name: "Signed in to GitHub on dev-1" });
  expect(done.className).toContain("ok-card");
  const b = within(done);
  expect(b.getAllByRole("listitem").map((li) => li.getAttribute("aria-label"))).toEqual([
    "Done: Click Sign in to GitHub",
    "Done: In the browser, paste the code and click Authorize",
  ]);
  expect(b.getByText("Account")).toBeTruthy();
  expect(b.getByText("octocat")).toBeTruthy();
  expect(b.getByText("Commits as")).toBeTruthy();
  expect(b.getByText("The Octocat")).toBeTruthy();
  expect(b.getByText("583231+octocat@users.noreply.github.com")).toBeTruthy();
  expect(b.getByText("git clone and git push now work on dev-1.")).toBeTruthy();
  await userEvent.click(b.getByRole("button", { name: "Done" }));
  expect(calls("github_done")).toEqual([{ id: "a" }]);
  act(() => emit({ ...state, github: [{ ...signedIn, commitsAs: null }] }));
  expect(screen.queryByRole("region", { name: "Signed in to GitHub on dev-1" })).toBeNull();
  const section = await details();
  expect(section.getByText("octocat")).toBeTruthy();
  expect(section.getByText("Signed in")).toBeTruthy();
  expect(section.queryByRole("button")).toBeNull();
});

test("github: the steps show in every mode, after the ADE's next step", async () => {
  for (const mode of ["instabox", "t3", "cmux", "orca", "paradev", "paseo", "herdr", "amp", "rex"]) {
    localStorage.setItem(modeKey("alex"), mode);
    const state = show([signedOut]);
    await screen.findByText("dev-1");
    await act(async () => {}); // The effect that tells the back end runs after the list shows.
    // Paseo's step came in the pick the screen shows (a pick of an ADE not on this computer
    // shows No ADE), as the back end heard of it.
    const cameIn = invoke.mock.calls.filter((c) => c[0] === "set_screen").at(-1)![1].ade;
    act(() => emit({ ...state, nextSteps: [{ sandboxId: "a", ade: "paseo", alias: "instabox-dev-1", address: "ssh://instabox-dev-1", seen: null, kind: null, repo: null, cameIn }] }));
    const row = within(rowOf("dev-1"));
    const regions = row.getAllByRole("region").map((r) => r.getAttribute("aria-label"));
    expect(regions, mode).toEqual(["Add instabox-dev-1 in Paseo", "Sign in to GitHub on dev-1"]);
    cleanup();
  }
});
