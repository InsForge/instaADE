import { act, cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import fixture from "./fixtures/state.json";
import { stepText } from "./NextSteps";
import type { AppState, GithubView, NextStepView } from "./types";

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
  // A test that picks an ADE leaves the next one the fixture's pick.
  localStorage.clear();
  vi.restoreAllMocks();
});

// Each came while T3 Code, the fixture's pick, was picked, such as after an Install from a
// sandbox's details: it shows in T3 Code too.
const orca: NextStepView = { sandboxId: "e", ade: "orca", alias: "instabox-dev-1", address: null, seen: null, kind: null, repo: null, cameIn: "t3" };
const paseo: NextStepView = { sandboxId: "a", ade: "paseo", alias: "instabox-dev-1", address: "ssh://instabox-dev-1", seen: null, kind: null, repo: null, cameIn: "t3" };
const paradev: NextStepView = { sandboxId: "f", ade: "paradev", alias: null, address: null, seen: null, kind: null, repo: null, cameIn: "t3" };

function show(nextSteps: NextStepView[]) {
  const state: AppState = { ...(structuredClone(fixture) as AppState), progress: null, oldApp: null, error: null, update: null, t3Switch: null, nextSteps };
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "get_state") return Promise.resolve(state);
    if (cmd === "agent_status") return Promise.resolve(false);
    return Promise.resolve();
  });
  render(<App />);
  return state;
}

const rowOf = (name: string) => screen.getByText(name).closest("li") as HTMLElement;

test("next steps: Orca's names the host, Sync and how to get a removed host back", () => {
  expect(stepText(orca)).toEqual({
    title: "Connect instabox-dev-1 in Orca",
    steps: ["Open Settings → SSH Hosts", "Click Sync ~/.ssh/config (Import in older Orca)", "Click Connect on instabox-dev-1", "Add project → /data/home"],
    note: "Not listed? Use … → Restore removed hosts",
    copy: { label: "Copy host name", text: "instabox-dev-1" },
    done: null,
  });
});

test("next steps: Paseo's says where to add the host, by the address it copies", () => {
  expect(stepText(paseo)).toEqual({
    title: "Add instabox-dev-1 in Paseo",
    steps: ["Open Settings → Hosts (Switch host in older Paseo) → Add host → Remote SSH", "Enter ssh://instabox-dev-1 and click Connect"],
    note: null,
    copy: { label: "Copy address", text: "ssh://instabox-dev-1" },
    done: null,
  });
});

test("next steps: Rex's says where to add the host in Rex 1.0, by the address it copies", () => {
  const rex: NextStepView = { ...paseo, ade: "rex" };
  expect(stepText(rex)).toEqual({
    title: "Add instabox-dev-1 in Rex",
    steps: ["Open Settings → Remote Hosts → Add Remote Host…", "Enter ssh://instabox-dev-1 as the URL and click Add"],
    note: null,
    copy: { label: "Copy address", text: "ssh://instabox-dev-1" },
    done: null,
  });
  // Rex cannot be asked about the host.
  expect(stepText({ ...rex, seen: "connected" })!.done).toBeNull();
});

test("next steps: Rex's says how to turn on Remote Control, or to paste the address in the form Rex opened", () => {
  const rex: NextStepView = { ...paseo, ade: "rex" };
  const off = stepText({ ...rex, kind: "allowControl" })!;
  expect(off.steps).toEqual(stepText(rex)!.steps);
  expect(off.note).toBe("Turn on Remote Control in Rex's Settings → General, and Open in Rex goes straight to this sandbox's session.");
  expect(stepText({ ...rex, kind: "addHostShown" })).toEqual({
    title: "Add instabox-dev-1 in Rex",
    steps: ["Paste ssh://instabox-dev-1 as the URL in Add Remote Host…", "Click Add"],
    note: null,
    copy: { label: "Copy address", text: "ssh://instabox-dev-1" },
    done: null,
  });
});

test("next steps: Paradev's names the button on this screen and copies nothing, since the address holds a token", () => {
  expect(stepText(paradev, "Connect")).toEqual({
    title: "Set up the host in Paradev",
    steps: ["Click Set up a host over SSH", "Paste the copied address (cleared after 1 min)", "Click Connect here again"],
    note: "Clipboard empty? Click Connect again.",
    copy: null,
    done: null,
  });
  // The details and the menu name that button Install Paradev.
  const details = stepText(paradev, "Install Paradev")!;
  expect([details.steps[2], details.note]).toEqual(["Click Install Paradev here again", "Clipboard empty? Click Install Paradev again."]);
  // No ADE without a next step has words for one.
  for (const ade of ["t3", "cmux", "herdr", "amp"] as const) expect(stepText({ ...paradev, ade })).toBeNull();
});

test("next steps: Herdr's says to install herdr-core in Herdr Desktop, then Open again", async () => {
  const herdr: NextStepView = { sandboxId: "a", ade: "herdr", alias: "instabox-dev-1", address: null, seen: null, kind: "installCore", repo: null, cameIn: "t3" };
  expect(stepText(herdr)).toEqual({
    title: "Install herdr-core in Herdr Desktop",
    steps: ["Install herdr-core when Herdr Desktop asks for it", "Click Open in Herdr here again"],
    note: null,
    copy: null,
    done: null,
  });
  // Under the sandbox's row, with Done and nothing to copy.
  show([herdr]);
  const step = await screen.findByRole("region", { name: "Install herdr-core in Herdr Desktop" });
  expect(within(step).getAllByRole("listitem").map((li) => li.textContent)).toEqual(stepText(herdr)!.steps);
  expect(within(step).queryByRole("button", { name: /Copy/ })).toBeNull();
  await userEvent.click(within(step).getByRole("button", { name: "Done" }));
  expect(invoke).toHaveBeenCalledWith("dismiss_next_step", { id: "a", ade: "herdr" });
});

test("next steps: Paradev's repo step has no plain text: its own block brings the repo", () => {
  // ParadevRepoStep.test.tsx covers that block.
  expect(stepText({ ...paradev, kind: "addRepo" })).toBeNull();
});

test("next steps: once Paradev's host runs, its repo block is the one Paradev block, with no word on git's name and email to set", async () => {
  const github: GithubView = { sandboxId: "f", status: "signedIn", login: "octocat", code: null, url: null, copied: false, commitsAs: null, later: false };
  const state = show([{ ...paradev, kind: "addRepo" }]);
  await screen.findByText("name-f");
  act(() => emit({ ...state, github: [github] }));
  const row = within(rowOf("name-f"));
  expect(row.getAllByRole("region").map((r) => r.getAttribute("aria-label"))).toEqual(["Bring your repo to Paradev"]);
  expect(row.queryByText(/user\.name|Open in Paradev again/)).toBeNull();
});

test("next steps: each shows on its own row, in plain short sentences", async () => {
  show([paseo, paradev]);
  const a = await within(await screen.findByText("name-a").then(() => rowOf("name-a"))).findByRole("region", { name: "Add instabox-dev-1 in Paseo" });
  expect(within(a).getAllByRole("listitem").map((li) => li.textContent)).toEqual(stepText(paseo)!.steps);
  expect(within(rowOf("name-f")).getByRole("region", { name: "Set up the host in Paradev" })).toBeTruthy();
  expect(within(rowOf("name-e")).queryByRole("region")).toBeNull();
  // Not a live region: its text does not interrupt a screen reader each time the state comes.
  expect(a.getAttribute("role")).toBeNull();
  for (const step of [orca, paseo, paradev]) {
    const words = JSON.stringify(stepText(step));
    expect(words).not.toMatch(/[—;]/);
  }
});

test("next steps: Done asks the back end to take the step off, in the list and in the details", async () => {
  const state = show([paseo]);
  await screen.findByText("name-a");
  await userEvent.click(screen.getByText("name-a"));
  const block = screen.getByRole("region", { name: "Add instabox-dev-1 in Paseo" });
  await userEvent.click(within(block).getByRole("button", { name: "Done" }));
  expect(invoke).toHaveBeenCalledWith("dismiss_next_step", { id: "a", ade: "paseo" });
  act(() => emit({ ...state, nextSteps: [] }));
  expect(screen.queryByRole("region", { name: "Add instabox-dev-1 in Paseo" })).toBeNull();
});

test("next steps: Copy copies what the user types in the app, and says why when it cannot", async () => {
  const user = userEvent.setup();
  show([paseo]);
  const block = within(await screen.findByRole("region", { name: "Add instabox-dev-1 in Paseo" }));
  // It reads only "Copy", so the block's buttons stay on one row; its name says what it copies.
  expect(block.getByRole("button", { name: "Copy address" }).textContent).toBe("Copy");
  await user.click(block.getByRole("button", { name: "Copy address" }));
  expect(await block.findByRole("button", { name: "Copied" })).toBeTruthy();
  expect(await navigator.clipboard.readText()).toBe("ssh://instabox-dev-1");
  vi.spyOn(navigator.clipboard, "writeText").mockRejectedValue(new Error("Clipboard access was denied"));
  await user.click(block.getByRole("button", { name: "Copied" }));
  expect((await block.findByRole("alert")).textContent).toBe("Clipboard access was denied");
  expect(block.getByRole("button", { name: "Copy address" })).toBeTruthy();
});

test("next steps: a new one scrolls into view once it is on the screen, and only once", async () => {
  const original = Element.prototype.scrollIntoView;
  const scroll = vi.fn();
  Element.prototype.scrollIntoView = scroll;
  try {
    const state = show([]);
    await screen.findByText("name-a");
    expect(scroll).not.toHaveBeenCalled();
    act(() => emit({ ...state, nextSteps: [paradev] }));
    expect(scroll).toHaveBeenCalledTimes(1);
    expect(scroll.mock.contexts[0]).toBe(screen.getByRole("region", { name: "Set up the host in Paradev" }));
    // Going to another screen and back does not scroll again.
    await userEvent.click(screen.getByText("name-a"));
    await userEvent.click(screen.getByRole("button", { name: "Back to sandboxes" }));
    expect(scroll).toHaveBeenCalledTimes(1);
    // A step that comes while another sandbox's details show scrolls once the list shows it.
    await userEvent.click(screen.getByText("name-e"));
    act(() => emit({ ...state, nextSteps: [paradev, paseo] }));
    expect(scroll).toHaveBeenCalledTimes(1);
    await userEvent.click(screen.getByRole("button", { name: "Back to sandboxes" }));
    expect(scroll).toHaveBeenCalledTimes(2);
    expect(scroll.mock.contexts[1]).toBe(screen.getByRole("region", { name: "Add instabox-dev-1 in Paseo" }));
  } finally {
    Element.prototype.scrollIntoView = original;
  }
});


test("next steps: Escape hides the popover, unless an open menu takes it first", async () => {
  show([paseo]);
  await screen.findByText("name-a");
  await userEvent.keyboard("{Escape}");
  expect(invoke.mock.calls.filter((c) => c[0] === "hide_popover")).toHaveLength(1);
  await userEvent.click(screen.getByRole("button", { name: "More actions for name-a" }));
  await userEvent.keyboard("{Escape}");
  expect(screen.queryByRole("menu")).toBeNull();
  expect(invoke.mock.calls.filter((c) => c[0] === "hide_popover")).toHaveLength(1);
});

test("next steps: each screen tells the back end which steps it shows, so only those hold the popover", async () => {
  show([paseo, paradev]);
  const screens = () => invoke.mock.calls.filter((c) => c[0] === "set_screen").map((c) => c[1]);
  await screen.findByText("name-a");
  // The list shows every step, in the picked ADE.
  expect(screens().at(-1)).toEqual({ account: "main", list: true, sandbox: null, ade: "t3" });
  // A sandbox's details show its own step only.
  await userEvent.click(screen.getByText("name-a"));
  expect(screens().at(-1)).toEqual({ account: "main", list: false, sandbox: "a", ade: "t3" });
  await userEvent.click(screen.getByRole("button", { name: "Back to sandboxes" }));
  expect(screens().at(-1)).toEqual({ account: "main", list: true, sandbox: null, ade: "t3" });
  // Another pick shows other steps: the back end hears of it too. No ADE is none.
  await userEvent.click(screen.getByRole("button", { name: /Switch ADE/ }));
  await userEvent.click(screen.getByRole("menuitemradio", { name: /cmux/ }));
  expect(screens().at(-1)).toEqual({ account: "main", list: true, sandbox: null, ade: "cmux" });
  await userEvent.click(screen.getByRole("button", { name: /Switch ADE/ }));
  await userEvent.click(screen.getByRole("menuitemradio", { name: /No ADE/ }));
  expect(screens().at(-1)).toEqual({ account: "main", list: true, sandbox: null, ade: null });
  // Settings shows none.
  await userEvent.click(screen.getByRole("button", { name: "Settings" }));
  expect(screens().at(-1)).toEqual({ account: "main", list: false, sandbox: null, ade: null });
});

test("next steps: signed out, Escape hides the popover though a menu was open at sign-out", async () => {
  const state = show([]);
  await screen.findByText("name-a");
  await userEvent.click(screen.getByRole("button", { name: /Switch ADE/ }));
  act(() => emit({ ...state, signedIn: false }));
  expect(screen.getByRole("button", { name: "Sign in with GitHub" })).toBeTruthy();
  await userEvent.keyboard("{Escape}");
  expect(invoke.mock.calls.filter((c) => c[0] === "hide_popover")).toHaveLength(1);
});

test("next steps: an ended session shows the sign-in screen, and Escape hides the popover there too", async () => {
  const state = show([]);
  await screen.findByText("name-a");
  await userEvent.click(screen.getByRole("button", { name: /Switch ADE/ }));
  // Still signed in on paper, but the session ended: the sign-in screen shows.
  act(() => emit({ ...state, error: { kind: "signedOut", message: "Signed out" } }));
  expect(screen.getByRole("button", { name: "Sign in with GitHub" })).toBeTruthy();
  await userEvent.keyboard("{Escape}");
  expect(invoke.mock.calls.filter((c) => c[0] === "hide_popover")).toHaveLength(1);
});

test("next steps: Orca's steps are done by what Orca says, and claim only its SSH connection", () => {
  const done = (seen: NextStepView["seen"]) => stepText({ ...orca, seen })!.done;
  expect(done(null)).toBeNull();
  expect(done("notListed")).toBe(0);
  // Listed after Sync; connected over SSH after Connect. Adding the project stays the user's.
  expect(done("listed")).toBe(2);
  expect(done("connected")).toBe(3);
  // Paseo and Paradev cannot be asked.
  expect(stepText({ ...paseo, seen: "connected" })!.done).toBeNull();
  // An Orca that answers is a recent one: its button says Sync, with no word on Import.
  expect(stepText({ ...orca, seen: "listed" })!.steps[1]).toBe("Click Sync ~/.ssh/config");
  expect(stepText(orca)!.steps[1]).toBe("Click Sync ~/.ssh/config (Import in older Orca)");
  // Once Orca reached the sandbox, one line says what is known and what is left.
  expect(stepText({ ...orca, seen: "connected" })!.note).toBe("SSH connected. Now add /data/home as a project.");
  expect(stepText({ ...orca, seen: "listed" })!.note).toBe("Not listed? Use … → Restore removed hosts");
});

test("next steps: a followed step marks where the user is, a plain one marks nothing", async () => {
  const steps = stepText(orca)!.steps;
  const state = show([orca]);
  const block = await screen.findByRole("region", { name: "Connect instabox-dev-1 in Orca" });
  const items = () => within(block).getAllByRole("listitem");
  // Not followed: plain numbered steps, none current.
  expect(items().map((li) => li.textContent)).toEqual(steps);
  expect(items().some((li) => li.getAttribute("aria-current"))).toBe(false);
  const marks = () => items().map((li) => li.getAttribute("aria-current") ?? li.getAttribute("aria-label")?.slice(0, 5) ?? "later");
  act(() => emit({ ...state, nextSteps: [{ ...orca, seen: "notListed" }] }));
  expect(marks()).toEqual(["step", "later", "later", "later"]);
  act(() => emit({ ...state, nextSteps: [{ ...orca, seen: "listed" }] }));
  expect(marks()).toEqual(["Done:", "Done:", "step", "later"]);
  expect(items()[0].getAttribute("aria-label")).toBe(`Done: ${steps[0]}`);
  act(() => emit({ ...state, nextSteps: [{ ...orca, seen: "connected" }] }));
  expect(marks()).toEqual(["Done:", "Done:", "Done:", "step"]);
  // The watch ended: plain again, and the button is still Done.
  act(() => emit({ ...state, nextSteps: [orca] }));
  expect(items().some((li) => li.getAttribute("aria-current"))).toBe(false);
  expect(within(block).getByRole("button", { name: "Done" })).toBeTruthy();
});

test("next steps: a project ready on the host ticks every Orca step and turns the block green until Done", async () => {
  expect(stepText({ ...orca, seen: "ready" })).toMatchObject({
    note: "Orca is ready. Open an agent in the project and send a prompt.",
    copy: null,
    done: 4,
  });
  const state = show([{ ...orca, seen: "connected" }]);
  const block = await screen.findByRole("region", { name: "Connect instabox-dev-1 in Orca" });
  // Connected only: the project step is current, and the block is not green.
  expect(block.className).not.toContain("ok-card");
  expect(within(block).getAllByRole("listitem")[3].getAttribute("aria-current")).toBe("step");
  act(() => emit({ ...state, nextSteps: [{ ...orca, seen: "ready" }] }));
  const items = within(block).getAllByRole("listitem");
  expect(items.map((li) => li.getAttribute("aria-label"))).toEqual(stepText({ ...orca, seen: "ready" })!.steps.map((s) => `Done: ${s}`));
  expect(items.some((li) => li.getAttribute("aria-current"))).toBe(false);
  expect(block.className).toContain("ok-card");
  expect(within(block).getByText("Orca is ready. Open an agent in the project and send a prompt.")).toBeTruthy();
  // Nothing left to copy: Done only.
  expect(within(block).getAllByRole("button").map((b) => b.textContent)).toEqual(["Done"]);
  await userEvent.click(within(block).getByRole("button", { name: "Done" }));
  expect(invoke).toHaveBeenCalledWith("dismiss_next_step", { id: "e", ade: "orca" });
});
