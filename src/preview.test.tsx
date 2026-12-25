import { act, cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import { StrictMode } from "react";

vi.mock("./hero/HeroCube", () => ({ HeroCube: () => null }));

vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => false,
  invoke: () => { throw new Error("Browser preview must not call native APIs"); },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => { throw new Error("Browser preview must not listen to native events"); },
}));

import App from "./App";
import {
  addAccount,
  cancelAddAccount,
  connectSandbox,
  createSandbox,
  deleteSandbox,
  dismissNextStep,
  getState,
  githubCancel,
  githubDone,
  githubLater,
  githubSignIn,
  githubStatus,
  openInAde,
  openSession,
  orbsRebuildImage,
  orbsSignIn,
  pause,
  setStartAtLogin,
  signIn,
  signOut,
  switchAccount,
} from "./api";

// Each test starts from the preview's own sample data: the next import of the preview module
// builds it again.
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.resetModules(); localStorage.clear(); });

test("browser preview renders, navigates and updates sample data without native APIs", async () => {
  render(<StrictMode><App /></StrictMode>);
  await userEvent.click(await screen.findByText("dev-workspace"));
  expect(screen.getByRole("button", { name: "Open in T3 Code" })).toBeTruthy();
  await userEvent.click(screen.getByRole("button", { name: "Copy pairing link" }));
  expect(await screen.findByRole("button", { name: "Copied!" })).toBeTruthy();
  await userEvent.click(screen.getByRole("button", { name: "Back to sandboxes" }));
  const open = vi.spyOn(window, "open").mockReturnValue(null);
  await userEvent.click(screen.getByRole("button", { name: "Open InstaBox dashboard" }));
  expect(open).toHaveBeenCalledWith("https://dashboard.instabox.sh/dashboard/machines", "_blank", "noopener,noreferrer");
  await act(() => pause("a"));
  expect(screen.getByRole("button", { name: "Resume dev-workspace" })).toBeTruthy();
  await userEvent.click(screen.getByRole("combobox", { name: "Workspace" }));
  await userEvent.click(screen.getByRole("option", { name: "org-team" }));
  expect(screen.getByRole("combobox", { name: "Workspace" }).textContent).toBe("org-team");
  await expect(openInAde("a", "t3")).rejects.toMatchObject({ kind: "other", message: expect.stringContaining("browser preview") });
});

test("preview update and connect actions preserve other connected ADEs", async () => {
  render(<App />);
  await screen.findByText("website");
  const website = within(screen.getByText("website").closest("li")!);
  await userEvent.click(website.getByRole("button", { name: "Update" }));
  expect(website.queryByRole("button", { name: "Update" })).toBeNull();
  const design = within(screen.getByText("design-system").closest("li")!);
  expect(design.getByRole("img", { name: "cmux" })).toBeTruthy();
  await userEvent.click(design.getByRole("button", { name: "Connect" }));
  expect(design.queryByRole("button", { name: "Connect" })).toBeNull();
  expect(design.getByRole("img", { name: "cmux" })).toBeTruthy();
  expect(design.getByRole("img", { name: "T3 Code" })).toBeTruthy();
});

test("preview shows every ADE: all eight in the switcher, Orca, Paradev, Paseo, Herdr, Amp and Rex on sample sandboxes", async () => {
  render(<App />);
  await screen.findByText("mobile-app");
  const mobile = within(screen.getByText("mobile-app").closest("li")!);
  expect(mobile.getByRole("img", { name: "Orca" })).toBeTruthy();
  expect(mobile.getByRole("img", { name: "Paradev" })).toBeTruthy();
  const design = within(screen.getByText("design-system").closest("li")!);
  expect(design.getByRole("img", { name: "Paseo" })).toBeTruthy();
  expect(design.getByRole("img", { name: "Herdr" })).toBeTruthy();
  const staging = within(screen.getByText("staging").closest("li")!);
  expect(staging.getByRole("img", { name: "Amp" })).toBeTruthy();
  expect(staging.getByRole("img", { name: "Rex" })).toBeTruthy();
  await userEvent.click(screen.getByRole("button", { name: /Switch ADE/ }));
  const names = screen.getAllByRole("menuitemradio").map((item) => item.querySelector(".strong")?.textContent);
  expect(names).toEqual(["No ADE", "T3 Code", "cmux", "Orca", "Paradev", "Paseo", "Herdr", "Amp", "Rex"]);
});

test("preview: Connect in Orca mode marks the sandbox, and its row says how to connect it until Done", async () => {
  render(<App />);
  await screen.findByText("experiment");
  await userEvent.click(screen.getByRole("button", { name: /Switch ADE/ }));
  await userEvent.click(screen.getByRole("menuitemradio", { name: /Orca/ }));
  const row = within(screen.getByText("experiment").closest("li")!);
  await userEvent.click(row.getByRole("button", { name: "Connect" }));
  const block = await row.findByRole("region", { name: "Connect instabox-experiment in Orca" });
  expect(row.getByRole("img", { name: "Orca" })).toBeTruthy();
  await userEvent.click(within(block).getByRole("button", { name: "Done" }));
  expect(row.queryByRole("region", { name: "Connect instabox-experiment in Orca" })).toBeNull();
  expect((await getState()).nextSteps).toEqual([]);
});

test("preview: Connect in Paseo mode marks the sandbox, and its row says where to add it in Paseo", async () => {
  render(<App />);
  await screen.findByText("experiment");
  await userEvent.click(screen.getByRole("button", { name: /Switch ADE/ }));
  await userEvent.click(screen.getByRole("menuitemradio", { name: /Paseo/ }));
  const row = within(screen.getByText("experiment").closest("li")!);
  await userEvent.click(row.getByRole("button", { name: "Connect" }));
  const block = await row.findByRole("region", { name: "Add instabox-experiment in Paseo" });
  expect(within(block).getByRole("button", { name: "Copy address" })).toBeTruthy();
  expect(row.getByRole("img", { name: "Paseo" })).toBeTruthy();
});

test("preview: Connect in Rex mode marks the sandbox, and its row says where to add it in Rex", async () => {
  render(<App />);
  await screen.findByText("experiment");
  await userEvent.click(screen.getByRole("button", { name: /Switch ADE/ }));
  await userEvent.click(screen.getByRole("menuitemradio", { name: /Rex/ }));
  const row = within(screen.getByText("experiment").closest("li")!);
  await userEvent.click(row.getByRole("button", { name: "Connect" }));
  const block = await row.findByRole("region", { name: "Add instabox-experiment in Rex" });
  expect(within(block).getByRole("button", { name: "Copy address" })).toBeTruthy();
  expect(row.getByRole("img", { name: "Rex" })).toBeTruthy();
});

test("preview Install Paradev hands the setup over and leaves the sandbox's mark as it was", async () => {
  const before = (await getState()).sandboxes.find((s) => s.name === "api-server")!;
  expect(before.ades).toEqual(["t3", "cmux"]);
  await connectSandbox(before.id, "paradev");
  const state = await getState();
  expect(state.sandboxes.find((s) => s.id === before.id)!.ades).toEqual(["t3", "cmux"]);
  // What to do in Paradev waits on the sandbox, and only there: no earlier test left a step.
  // No screen told the preview of a pick: it came in No ADE.
  expect(state.nextSteps).toEqual([{ sandboxId: before.id, ade: "paradev", alias: null, address: null, seen: null, kind: null, repo: null, cameIn: null }]);
  // Deleting the sandbox takes it along.
  await deleteSandbox(before.id);
  expect((await getState()).nextSteps).toEqual([]);
});

test("preview: a fake GitHub sign-in shows a sample code, then a sample account until Done", async () => {
  vi.useFakeTimers();
  try {
    const github = async (id: string) => (await getState()).github.find((g) => g.sandboxId === id);
    const sandboxes = (await getState()).sandboxes;
    const id = sandboxes.find((s) => s.state === "running")!.id;
    // A sandbox that sleeps is not checked.
    const asleep = sandboxes.find((s) => s.state !== "running")!.id;
    await githubStatus(asleep);
    expect(await github(asleep)).toBeUndefined();
    await githubStatus(id);
    expect((await github(id))?.status).toBe("signedOut");
    let signIn = githubSignIn(id);
    expect((await github(id))?.status).toBe("starting");
    await vi.advanceTimersByTimeAsync(600);
    expect(await github(id)).toMatchObject({ status: "signing", code: "4F2A-91BC", copied: true });
    await githubCancel(id);
    await signIn;
    expect((await github(id))?.status).toBe("signedOut");
    signIn = githubSignIn(id);
    await vi.advanceTimersByTimeAsync(10000);
    await signIn;
    expect(await github(id)).toMatchObject({ status: "signedIn", login: "octocat", commitsAs: { name: "The Octocat" } });
    await githubDone(id);
    expect((await github(id))?.commitsAs).toBeNull();
    await githubLater(id);
    expect((await github(id))?.later).toBe(true);
  } finally {
    vi.useRealTimers();
  }
});

test("preview: ?sandboxes= fills the list, and a fake create lists the new sandbox last, then sets it up", async () => {
  window.history.replaceState(null, "", "/?sandboxes=12");
  vi.useFakeTimers();
  try {
    expect((await getState()).sandboxes).toHaveLength(12);
    const made = createSandbox("main", { name: "dev-1", vcpus: 4, memMiB: 8192, ade: "orca" });
    expect((await getState()).progress).toEqual({ kind: "create", step: "creating", machineId: null, ade: "orca", error: null });
    await vi.advanceTimersByTimeAsync(1500);
    let state = await getState();
    const last = state.sandboxes.at(-1)!;
    expect(state.sandboxes).toHaveLength(13);
    expect(last).toMatchObject({ name: "dev-1", state: "creating", size: "4 vCPU / 8 GB", ades: [] });
    expect(state.progress?.machineId).toBe(last.id);
    await vi.advanceTimersByTimeAsync(1500);
    expect((await getState()).progress?.step).toBe("installing");
    await vi.advanceTimersByTimeAsync(1500);
    await made;
    state = await getState();
    expect(state.progress).toBeNull();
    expect(state.sandboxes.at(-1)).toMatchObject({ name: "dev-1", state: "running", ades: ["orca"] });
    expect(state.nextSteps).toEqual([expect.objectContaining({ sandboxId: last.id, ade: "orca", alias: "instabox-dev-1" })]);
  } finally {
    vi.useRealTimers();
    window.history.replaceState(null, "", "/");
  }
});

test("preview: signing out drops the next steps, as the app does", async () => {
  const sandbox = (await getState()).sandboxes.find((s) => s.name === "experiment")!;
  // The sandbox the Paradev test deleted is back: each test has the sample data.
  expect((await getState()).sandboxes.some((s) => s.name === "api-server")).toBe(true);
  await connectSandbox(sandbox.id, "orca");
  expect((await getState()).nextSteps).toHaveLength(1);
  await signOut("main");
  await signIn("main", "github");
  const state = await getState();
  expect(state.nextSteps).toEqual([]);
  // The account is back with its sandboxes.
  expect(state.accounts.map((x) => x.login)).toEqual([state.login]);
  expect(state.sandboxes.some((s) => s.id === sandbox.id)).toBe(true);
});

test("preview: ?step=paradev-repo shows Paradev's one block on a new sandbox, whose session waits for the GitHub sign-in", async () => {
  window.history.replaceState(null, "", "/?step=paradev-repo&github=signedIn");
  try {
    const state = await getState();
    const id = state.nextSteps[0].sandboxId;
    // The step comes once the host runs, which marks the sandbox with Paradev.
    expect(state.sandboxes.find((s) => s.id === id)!.ades).toContain("paradev");
    render(<App />);
    const row = within((await screen.findByText("dev-workspace")).closest("li")!);
    // The account of the sign-in shows in the block's step 1, not in a block of its own.
    expect(row.getAllByRole("region").map((r) => r.getAttribute("aria-label"))).toEqual(["Bring your repo to Paradev"]);
    await expect(openSession(id)).resolves.toBeUndefined();
    // Done on the block ends the account block too, as in the app.
    await act(() => dismissNextStep(id, "paradev"));
    expect(row.queryAllByRole("region")).toEqual([]);
    expect((await getState()).github[0].commitsAs).toBeNull();
    // A new sandbox: before the sign-in, git has no name or email, so no session.
    cleanup();
    vi.resetModules();
    window.history.replaceState(null, "", "/?step=paradev-repo");
    await expect(openSession(id)).rejects.toMatchObject({
      message: "Paradev needs git's name and email on dev-workspace for a session. Click Sign in to GitHub first. It sets them.",
    });
  } finally {
    window.history.replaceState(null, "", "/");
  }
});

test("preview: ?firstRun= shows each first-run screen, again at each load", async () => {
  const load = async (firstRun: string) => {
    cleanup();
    vi.resetModules();
    window.history.replaceState(null, "", `/?firstRun=${firstRun}`);
    render(<App />);
  };
  const tip = () => screen.queryByRole("note", { name: "Tip" });
  try {
    await load("picker");
    await userEvent.click(await screen.findByRole("radio", { name: /^Orca/ }));
    await userEvent.click(screen.getByRole("button", { name: "Continue with Orca" }));
    expect(screen.getByText("It opens in Orca as soon as it is ready.")).toBeTruthy();
    expect(tip()).toBeTruthy();
    // A new load asks again, with No ADE picked.
    await load("picker");
    expect((await screen.findByRole("radio", { checked: true })).textContent).toBe("No ADE" + "Sandboxes only, with SSH");

    await load("empty");
    expect(await screen.findByText("It opens in Orca as soon as it is ready.")).toBeTruthy();
    expect(tip()).toBeTruthy();
    await load("empty-no-ade");
    expect(await screen.findByRole("heading", { name: "Create your first sandbox" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "ADE: No ADE. Switch ADE" })).toBeTruthy();
    expect(screen.queryByText(/It opens in/)).toBeNull();

    // The sample list, with the tip again after it was dismissed.
    await load("tip");
    await screen.findByText("dev-workspace");
    await userEvent.click(within(tip()!).getByRole("button", { name: "Got it" }));
    await load("tip");
    await screen.findByText("dev-workspace");
    expect(tip()).toBeTruthy();
  } finally {
    window.history.replaceState(null, "", "/");
  }
});

test("preview: ?accounts=2 switches between sample accounts", async () => {
  window.history.replaceState(null, "", "/?accounts=2");
  try {
    render(<App />);
    await screen.findByText("dev-workspace");
    const pick = async (name: string) => {
      await userEvent.click(screen.getByRole("combobox", { name: /^Account/ }));
      await userEvent.click(screen.getByRole("option", { name }));
    };
    await pick("acme-work, needs you");
    // A new user of this computer is asked once where they code.
    await userEvent.click((await screen.findAllByRole("radio")).find((r) => r.dataset.mode === "orca")!);
    await userEvent.click(screen.getByRole("button", { name: /^Continue/ }));
    expect(await screen.findByText("billing-service")).toBeTruthy();
    expect(screen.queryByText("dev-workspace")).toBeNull();
    await pick("preview");
    expect(await screen.findByText("dev-workspace")).toBeTruthy();
    // Its next step still waits there.
    await userEvent.click(screen.getByRole("combobox", { name: /^Account/ }));
    expect(screen.getByRole("option", { name: "acme-work, needs you" })).toBeTruthy();
    await userEvent.keyboard("{Escape}");
    await pick("Add account");
    await userEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(await screen.findByText("dev-workspace")).toBeTruthy();
  } finally {
    window.history.replaceState(null, "", "/");
  }
});

test("preview: a new sample account shows a code and a link, and Cancel goes back to the one before", async () => {
  window.history.replaceState(null, "", "/?accounts=2");
  vi.useFakeTimers();
  try {
    await getState();
    await switchAccount("acme-work");
    // Its plan is a paid one in all that shows it.
    const work = await getState();
    expect([work.tier, work.orbs.allowed, work.sleepChoices.map((c) => c.seconds)]).toEqual(["pro", true, [1800, 0]]);
    await addAccount();
    expect((await getState()).sleepChoices).toEqual(work.sleepChoices);
    let signing = signIn((await getState()).accountId, "github");
    expect(await getState()).toMatchObject({ signedIn: false, signInCode: "4F2A-91BC", signInUrl: "https://example.invalid/device" });
    await cancelAddAccount();
    expect((await getState()).accountId).toBe("acme-work");
    await vi.advanceTimersByTimeAsync(8000);
    await signing;
    expect((await getState()).accounts).toHaveLength(2);
    await addAccount();
    signing = signIn((await getState()).accountId, "github");
    await vi.advanceTimersByTimeAsync(8000);
    await signing;
    const { accounts, login, signInCode } = await getState();
    expect([accounts.length, login, signInCode]).toEqual([3, "preview-3", null]);
    await signOut(accounts[2].id);
    expect((await getState()).login).toBe("preview");
  } finally {
    vi.useRealTimers();
    window.history.replaceState(null, "", "/");
  }
});

test("preview: what takes a while ends when its account signs out", async () => {
  window.history.replaceState(null, "", "/?accounts=2");
  vi.useFakeTimers();
  try {
    await getState();
    await switchAccount("acme-work");
    const { id } = (await getState()).sandboxes[0];
    const running = Promise.allSettled([createSandbox("acme-work", { name: "dev-1", vcpus: 4, memMiB: 8192 }), githubSignIn(id)]);
    await vi.advanceTimersByTimeAsync(1000);
    await signOut("acme-work");
    const shown = await getState();
    await vi.advanceTimersByTimeAsync(20_000);
    expect((await running).map((r) => r.status)).toEqual(["rejected", "rejected"]);
    expect(await getState()).toEqual(shown);
    // So does the sign-out of the only account, whose id stays.
    const last = Promise.allSettled([createSandbox("main", { name: "dev-2", vcpus: 4, memMiB: 8192 }), githubSignIn(shown.sandboxes[0].id)]);
    await vi.advanceTimersByTimeAsync(2000);
    await signOut("main");
    const out = await getState();
    await vi.advanceTimersByTimeAsync(20_000);
    expect((await last).map((r) => r.status)).toEqual(["rejected", "rejected"]);
    expect(await getState()).toEqual(out);
    expect(vi.getTimerCount()).toBe(0);
    // Nothing half done is left for the next sign-in.
    await signIn("main", "github");
    const again = await getState();
    expect([again.login, again.progress]).toEqual(["preview", null]);
    expect(again.sandboxes).toEqual(shown.sandboxes);
    // Also when that sign-in comes before the command goes on.
    const quick = Promise.allSettled([createSandbox("main", { name: "dev-3", vcpus: 4, memMiB: 8192 })]);
    await signOut("main");
    await signIn("main", "github");
    await vi.advanceTimersByTimeAsync(20_000);
    expect((await quick)[0].status).toBe("rejected");
    expect(await getState()).toEqual(again);
    // The sample data comes back in the last account, whichever one that was: its id stays.
    await addAccount();
    const { accountId } = await getState();
    const added = signIn(accountId, "github");
    await vi.advanceTimersByTimeAsync(8000);
    await added;
    await signOut("main");
    await signOut(accountId);
    await signIn(accountId, "github");
    expect(await getState()).toMatchObject({ accountId, accounts: [{ id: accountId }], sandboxes: shown.sandboxes });
  } finally {
    vi.useRealTimers();
    window.history.replaceState(null, "", "/");
  }
});

test("preview: the Amp orbs of an account stay with it, and what it waits for ends with it", async () => {
  window.history.replaceState(null, "", "/?orbs=signin&error=t3-pair");
  vi.useFakeTimers();
  try {
    const { orbs, error } = await getState();
    expect([orbs.providerId, error !== null]).toEqual(["preview-amp-orb-provider", true]);
    await addAccount();
    const added = await getState();
    expect(added.orbs).toEqual({ ...orbs, providerId: null, status: null });
    expect(added.accounts).toMatchObject([{ id: "main", attention: true }]);
    await cancelAddAccount();
    await Promise.all([orbsSignIn("main"), orbsRebuildImage("main")]);
    await signOut("main");
    const out = await getState();
    expect(out).toMatchObject({ signedIn: false, error: null });
    // Vitest fails when a rejection has no handler.
    await vi.advanceTimersByTimeAsync(20_000);
    expect(await getState()).toEqual(out);
  } finally {
    vi.useRealTimers();
    window.history.replaceState(null, "", "/");
  }
});

test("preview: what takes a while goes on once its account shows again, and what is of the computer is in both", async () => {
  window.history.replaceState(null, "", "/?accounts=2");
  vi.useFakeTimers();
  try {
    const { id } = (await getState()).sandboxes[0];
    const running = [createSandbox("main", { name: "dev-1", vcpus: 4, memMiB: 8192, ade: "orca" }), githubSignIn(id), setStartAtLogin(true)];
    await switchAccount("acme-work");
    await vi.advanceTimersByTimeAsync(9000);
    const work = await getState();
    expect(work.sandboxes.map((s) => s.name)).toEqual(["billing-service", "data-pipeline"]);
    expect([work.progress, work.github, work.startAtLogin]).toEqual([null, [], true]);
    await switchAccount("main");
    await vi.advanceTimersByTimeAsync(20_000);
    await Promise.all(running);
    const main = await getState();
    expect(main.progress).toBeNull();
    expect(main.sandboxes.at(-1)).toMatchObject({ name: "dev-1", state: "running", ades: ["orca"] });
    expect(main.github.find((g) => g.sandboxId === id)?.status).toBe("signedIn");
  } finally {
    vi.useRealTimers();
    window.history.replaceState(null, "", "/");
  }
});
