import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import fixture from "./fixtures/state.json";
import { modeKey, tipKey } from "./mode";
import type { AccountView, AppState } from "./types";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a), isTauri: () => true }));
vi.mock("./hero/HeroCube", () => ({ HeroCube: () => null }));
let emit: (s: AppState) => void = () => {};
vi.mock("@tauri-apps/api/event", () => ({
  listen: (name: string, cb: (e: { payload: unknown }) => void) => {
    if (name === "state") emit = (s) => act(() => cb({ payload: s }));
    return Promise.resolve(() => {});
  },
}));

import App from "./App";

const ALEX: AccountView = { id: "main", login: "alex", status: "signedIn", attention: false };
const BO: AccountView = { id: "0123456789ab", login: "bo", status: "signedIn", attention: false };

const box = (id: string, name: string) => ({ ...fixture.sandboxes[2], id, name });
/** What the back end sends while alex shows, and while bo does. */
const alex = { ...fixture, seq: 1, accounts: [ALEX, BO], accountId: ALEX.id, login: "alex", sandboxes: [box("m-alex", "alex-box")],
  error: null, progress: null, oldApp: null, t3Switch: null, nextSteps: [], github: [] } as unknown as AppState;
const bo: AppState = { ...alex, seq: 2, accountId: BO.id, login: "bo", sandboxes: [box("m-bo", "bo-box") as AppState["sandboxes"][number]] };
/** The sign-in of an account that is not in the list yet. */
const adding: AppState = { ...alex, seq: 3, accountId: "ba9876543210", login: null, signedIn: false, sandboxes: [], orgs: [], orgId: null };

let answers: Record<string, () => unknown> = {};
function show(state: AppState) {
  invoke.mockImplementation((cmd: string) => {
    if (cmd in answers) return Promise.resolve().then(answers[cmd]);
    return Promise.resolve(cmd === "get_state" ? state : undefined);
  });
  return render(<App />);
}
const calls = (cmd: string) => invoke.mock.calls.filter((c) => c[0] === cmd).map((c) => c[1]);
const switcher = () => screen.getByRole("combobox", { name: /^Account/ });

beforeEach(() => {
  answers = {};
  for (const login of ["alex", "bo"]) {
    localStorage.setItem(modeKey(login), login === "alex" ? "t3" : "orca");
    localStorage.setItem(tipKey(login), "seen");
  }
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  invoke.mockReset();
  localStorage.clear();
  // jsdom has none: a test that needs one puts it there.
  Reflect.deleteProperty(navigator, "clipboard");
});

test("the footer switches to another account and adds one", async () => {
  show(alex);
  await userEvent.click(await screen.findByRole("combobox", { name: "Account alex" }));
  const options = screen.getAllByRole("option");
  expect(options.map((o) => o.getAttribute("aria-label"))).toEqual(["alex", "bo", "Add account"]);
  expect(options[0].getAttribute("aria-selected")).toBe("true");
  await userEvent.click(options[1]);
  expect(calls("switch_account")).toEqual([{ account: BO.id }]);
  await userEvent.click(switcher());
  await userEvent.click(screen.getByRole("option", { name: "Add account" }));
  expect(calls("add_account")).toHaveLength(1);
});

test("one account has the switcher too, to add a second", async () => {
  show({ ...alex, accounts: [ALEX] });
  await userEvent.click(await screen.findByRole("combobox", { name: "Account alex" }));
  expect(screen.getAllByRole("option").map((o) => o.getAttribute("aria-label"))).toEqual(["alex", "Add account"]);
});

test("an account the server did not name yet has a name of its own only beside others", async () => {
  const nameless: AccountView = { ...ALEX, login: null };
  show({ ...alex, login: null, accounts: [nameless] });
  await userEvent.click(await screen.findByRole("button", { name: /^Settings/ }));
  const names = () => [...document.querySelectorAll(".account-name")].map((n) => n.textContent);
  expect(names()).toEqual(["Signed in"]);
  emit({ ...bo, accounts: [nameless, BO] });
  await userEvent.click(screen.getByRole("button", { name: /^Settings/ }));
  expect(names()).toEqual(["Unknown account", "bo"]);
  expect(screen.getByRole("button", { name: "Switch to Unknown account" })).toBeTruthy();
});

test("another account shows on its list, with its own ADE", async () => {
  show(alex);
  await userEvent.click(await screen.findByRole("button", { name: /^Settings/ }));
  expect(screen.queryByText("alex-box")).toBeNull();
  emit(bo);
  expect(screen.getByText("bo-box")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Back to sandboxes" })).toBeNull();
  expect(document.querySelector("main")!.dataset.mode).toBe("orca");
  // The back end hears of the screen and the pick of the account that shows now.
  expect(calls("set_screen").at(-1)).toEqual({ account: BO.id, list: true, sandbox: null, ade: "orca" });
  // A state from before the switch that comes late does not bring alex back.
  emit({ ...alex, seq: 1 });
  expect(screen.getByText("bo-box")).toBeTruthy();
  emit({ ...alex, seq: 9 });
  expect(screen.getByText("alex-box")).toBeTruthy();
  expect(document.querySelector("main")!.dataset.mode).toBe("t3");
});

test("an error of the account before goes with a switch", async () => {
  answers.switch_org = () => Promise.reject({ kind: "other", message: "alex's error" });
  show(alex);
  await userEvent.click(await screen.findByRole("combobox", { name: "Workspace" }));
  await userEvent.click(screen.getByRole("option", { name: "org-team" }));
  expect(await screen.findByText("alex's error")).toBeTruthy();
  emit(bo);
  expect(screen.queryByText("alex's error")).toBeNull();
});

/** A command that is still running, to end after a switch. */
function running(cmd: string) {
  let end!: () => void;
  const p = new Promise<void>((resolve) => (end = resolve));
  answers[cmd] = () => p;
  return () => act(async () => end());
}

test("a delete that ends after a switch does not send the other account to T3 Code", async () => {
  const end = running("delete");
  show({ ...alex, sandboxes: [{ ...alex.sandboxes[0], connected: true, ades: ["t3"] }] });
  await userEvent.click(await screen.findByRole("button", { name: "More actions for alex-box" }));
  await userEvent.click(screen.getByRole("menuitem", { name: "Delete sandbox" }));
  await userEvent.click(screen.getByRole("menuitem", { name: "Confirm delete" }));
  expect(calls("delete")).toHaveLength(1);
  emit(bo);
  await end();
  expect(document.querySelector(".banner")).toBeNull();
});

/** Opens a screen of alex, whose buttons the next test clicks. */
const SCREENS: [string, () => Promise<unknown>][] = [
  ["the list", () => screen.findByText("alex-box")],
  ["the menu of a sandbox", () => press("More actions for alex-box")],
  ["the details", () => userEvent.click(screen.getByText("alex-box"))],
  ["a new sandbox", async () => {
    await press("New sandbox");
    await userEvent.type(screen.getByRole("textbox", { name: "Name" }), "alex-new");
  }],
  ["Settings", () => press(/^Settings/)],
  ["Amp orbs", async () => {
    await press(/^Settings/);
    const section = screen.getByRole("heading", { name: "Amp orbs" }).parentElement!;
    await userEvent.click(within(section).getByRole("button"));
  }],
];
const press = async (name: string | RegExp) => userEvent.click(await screen.findByRole("button", { name }));

/** Everything a click on alex's screen can start, on an account that has it all. */
const full = {
  ...alex,
  tier: "pro",
  sandboxes: [{ ...alex.sandboxes[0], connected: true, ades: ["t3", "herdr"], updatePending: true }],
  orgs: [...alex.orgs, { id: "org-more", name: "more", tier: "pro", personal: false }],
  orbs: { allowed: true, step: null, providerId: null, status: null },
  progress: { kind: "connect", step: "installing", machineId: "m-alex", ade: "t3", error: { kind: "other", message: "It failed" } },
  error: { kind: "other", message: "It failed" },
  oldApp: "/Applications/Instabox.app",
  update: { ...(fixture.update as object), version: "9.9.9" },
} as unknown as AppState;

test.each(SCREENS)("whatever a click on %s starts, its failure does not reach the account that shows next", async (_, open) => {
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: () => Promise.resolve() } });
  const waiting: ((e: unknown) => void)[] = [];
  const start = async () => {
    show(full);
    // Every command but the reads the screens need waits until it is told to fail.
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "get_state") return Promise.resolve(full);
      if (cmd === "set_screen") return Promise.resolve();
      const p = new Promise((__, reject) => waiting.push(reject));
      p.catch(() => {});
      return p;
    });
    await screen.findByText("alex-box");
    await open();
  };
  const buttons = () => [...document.querySelectorAll<HTMLElement>("main button, main [role=menuitem], main [role=option]")];
  // The ids React gives are not what the user sees.
  const looks = () => document.querySelector("main")!.outerHTML.replace(/_r_\w+_/g, "id");

  await start();
  const count = buttons().length;
  emit(bo);
  const want = looks();
  cleanup();
  expect(count).toBeGreaterThan(3);

  let started = 0;
  for (let n = 0; n < count; n++) {
    waiting.length = 0;
    await start();
    const button = buttons()[n];
    const before = waiting.length;
    // Twice, since some ask first, such as Delete.
    await userEvent.click(button);
    if (button.isConnected) await userEvent.click(button);
    if (waiting.length > before) started++;
    emit(bo);
    await act(async () => waiting.forEach((fail, i) => fail({ kind: ["other", "signedOut", "freeLimit"][i % 3], message: "alex's late error" })));
    expect(looks(), `after a click on ${button.textContent || button.getAttribute("aria-label")}`).toBe(want);
    cleanup();
  }
  expect(started).toBeGreaterThan(0);
}, 20_000);

test("a switch closes the menu of a sandbox, and the ADE switcher", async () => {
  // Both accounts share the workspace of this sandbox.
  const shared = { ...bo, sandboxes: alex.sandboxes };
  show(alex);
  await userEvent.click(await screen.findByRole("button", { name: "More actions for alex-box" }));
  expect(screen.getByRole("menu")).toBeTruthy();
  emit(shared);
  expect(screen.queryByRole("menu")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: /Switch ADE$/ }));
  expect(screen.getByRole("menu")).toBeTruthy();
  emit({ ...alex, seq: 5 });
  expect(screen.queryByRole("menu")).toBeNull();
});

test("a sandbox in the making keeps its name after a switch there and back", async () => {
  running("create_sandbox");
  const progress: AppState["progress"] = { kind: "create", step: "creating", machineId: null, ade: null, error: null };
  show(alex);
  await userEvent.click(await screen.findByRole("button", { name: "New sandbox" }));
  const name = screen.getByRole("textbox", { name: "Name" });
  await userEvent.clear(name);
  await userEvent.type(name, "alex-new");
  await userEvent.click(screen.getByRole("button", { name: "Create sandbox" }));
  emit({ ...alex, seq: 5, progress });
  expect(screen.getByText("alex-new")).toBeTruthy();
  // Also while bo's own create runs, which began before the popover was opened.
  emit({ ...bo, seq: 6, progress });
  expect(screen.queryByText("alex-new")).toBeNull();
  emit({ ...alex, seq: 7, progress });
  expect(screen.getByText("alex-new")).toBeTruthy();
});

test("the ADE picked in one new account is not the pick of the next", async () => {
  localStorage.clear();
  const picked = () => screen.getAllByRole("radio").find((r) => r.getAttribute("aria-checked") === "true")!.dataset.mode;
  show(alex);
  await screen.findByText("Where do you code?");
  const first = picked();
  await userEvent.click(screen.getAllByRole("radio").find((r) => r.dataset.mode !== first)!);
  expect(picked()).not.toBe(first);
  emit(bo);
  expect(picked()).toBe(first);
});

test("a command of a screen names its account, and a sandbox is enough", async () => {
  show(bo);
  await userEvent.click(await screen.findByRole("button", { name: "New sandbox" }));
  await userEvent.type(screen.getByRole("textbox", { name: "Name" }), "bo-new");
  await userEvent.click(screen.getByRole("button", { name: "Create sandbox" }));
  expect(calls("create_sandbox")).toEqual([expect.objectContaining({ account: BO.id, name: "bo-new" })]);
  await userEvent.click(await screen.findByRole("combobox", { name: "Workspace" }));
  await userEvent.click(screen.getByRole("option", { name: "org-team" }));
  expect(calls("switch_org")).toEqual([{ account: BO.id, orgId: "org-team" }]);
  await userEvent.click(screen.getByRole("button", { name: "Pause bo-box" }));
  expect(calls("pause")).toEqual([{ id: "m-bo" }]);
});

test("the keyboard goes on from the account button after a switch", async () => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  show(alex);
  await screen.findByText("alex-box");
  expect(document.activeElement).toBe(document.body);
  switcher().focus();
  await userEvent.keyboard("{Enter}{ArrowDown}{Enter}");
  expect(calls("switch_account")).toEqual([{ account: BO.id }]);
  emit(bo);
  expect(document.activeElement).toBe(switcher());
  // An account that picked no ADE yet is asked for one: the arrow keys move from the pick.
  emit({ ...alex, seq: 3, accountId: "aaaaaaaaaaaa", login: "cara", accounts: [ALEX, BO, { ...BO, id: "aaaaaaaaaaaa", login: "cara" }] });
  expect(document.activeElement?.getAttribute("aria-checked")).toBe("true");
  // A new account shows its sign-in, and Settings keeps the keyboard when a row goes.
  emit(adding);
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Sign in with GitHub" }));
  emit({ ...alex, seq: 4 });
  await userEvent.click(screen.getByRole("button", { name: /^Settings/ }));
  await userEvent.click(screen.getByRole("button", { name: "Sign out bo" }));
  screen.getByRole("button", { name: "Confirm sign out bo" }).focus();
  await userEvent.keyboard("{Enter}");
  emit({ ...alex, seq: 5, accounts: [ALEX] });
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Add account" }));
});

test("an account that needs the user is marked in the footer", async () => {
  show({ ...alex, accounts: [ALEX, { ...BO, attention: true }] });
  await userEvent.click(await screen.findByRole("combobox", { name: "Account alex, another account needs you" }));
  expect(screen.getByRole("option", { name: "bo, needs you" })).toBeTruthy();
  // The account on the screen shows its own errors, so it gets no mark.
  emit({ ...alex, seq: 5, accounts: [{ ...ALEX, attention: true }, BO] });
  expect(screen.getByRole("combobox", { name: "Account alex" })).toBeTruthy();
  // One whose session ended waits for its sign-in.
  emit({ ...alex, seq: 6, accounts: [ALEX, { ...BO, status: "signedOut" }] });
  expect(screen.getByRole("combobox", { name: "Account alex, another account needs you" })).toBeTruthy();
});

test("Settings lists every account, with a switch and its own sign-out", async () => {
  show({ ...alex, accounts: [ALEX, BO, { ...BO, id: "aaaaaaaaaaaa", login: "cara", status: "signedOut" }] });
  await userEvent.click(await screen.findByRole("button", { name: /^Settings/ }));
  const rows = within(screen.getByRole("list", { name: "Accounts" })).getAllByRole("listitem");
  expect(rows.map((r) => r.querySelector(".account-identity")!.textContent)).toEqual(["alexOn screen now", "bo", "caraSigned out"]);
  expect(within(rows[0]).queryByRole("button", { name: /Switch/ })).toBeNull();
  await userEvent.click(within(rows[1]).getByRole("button", { name: "Switch to bo" }));
  expect(calls("switch_account")).toEqual([{ account: BO.id }]);
  await userEvent.click(within(rows[1]).getByRole("button", { name: "Sign out bo" }));
  expect(calls("sign_out")).toEqual([]);
  await userEvent.click(within(rows[1]).getByRole("button", { name: "Confirm sign out bo" }));
  // The keychain kept a secret of bo, so bo stays, and the next click only asks again.
  expect(within(rows[1]).getByRole("button", { name: "Sign out bo" })).toBeTruthy();
  await userEvent.click(within(rows[2]).getByRole("button", { name: "Remove cara" }));
  await userEvent.click(within(rows[2]).getByRole("button", { name: "Confirm remove cara" }));
  expect(calls("sign_out")).toEqual([{ account: BO.id }, { account: "aaaaaaaaaaaa" }]);
  await userEvent.click(within(rows[2]).getByRole("button", { name: "Sign in again as cara" }));
  expect(calls("switch_account")).toHaveLength(2);
  await userEvent.click(screen.getByRole("button", { name: "Add account" }));
  expect(calls("add_account")).toHaveLength(1);
});

test("a double click on Sign out ends one account, also when the next one takes its place", async () => {
  const cara: AccountView = { ...BO, id: "aaaaaaaaaaaa", login: "cara" };
  show({ ...alex, accounts: [ALEX, BO, cara] });
  await userEvent.click(await screen.findByRole("button", { name: /^Settings/ }));
  const second = () => screen.getAllByRole("button", { name: /sign out/i })[1];
  // The list is without bo as soon as the sign-out is asked for.
  answers.sign_out = () => emit({ ...alex, seq: 5, accounts: [ALEX, cara] });
  const twice = async () => {
    for (const detail of [1, 2]) await act(async () => void fireEvent.click(second(), { detail }));
  };
  // The first double click only asks.
  await twice();
  expect(second().textContent).toBe("Confirm sign out");
  expect(calls("sign_out")).toEqual([]);
  await twice();
  expect(second().textContent).toBe("Sign out");
  expect(calls("sign_out")).toEqual([{ account: BO.id }]);
});

test("a double click on Confirm sign out ends one account of two, though the other one's button does not ask", async () => {
  show({ ...bo, accounts: [ALEX, BO] });
  await userEvent.click(await screen.findByRole("button", { name: /^Settings/ }));
  const first = () => screen.getAllByRole("button", { name: /sign out/i })[0];
  answers.sign_out = () => emit({ ...bo, seq: 5, accounts: [BO] });
  await userEvent.click(first());
  expect(first().textContent).toBe("Confirm sign out");
  for (const detail of [1, 2]) await act(async () => void fireEvent.click(first(), { detail }));
  expect(first().textContent).toBe("Sign out");
  expect(calls("sign_out")).toEqual([{ account: ALEX.id }]);
});

test("the second click of a double click does nothing on the screen the first one brought", async () => {
  show(alex);
  await userEvent.click(await screen.findByRole("button", { name: /^Settings/ }));
  const twice = (e: HTMLElement, detail: number) => fireEvent.click(e, { detail });
  twice(screen.getByRole("button", { name: "Switch to bo" }), 1);
  emit(bo);
  const pause = screen.getByRole("button", { name: "Pause bo-box" });
  twice(pause, 2);
  expect(calls("pause")).toEqual([]);
  // Two quick clicks that both land here are meant for what is here.
  twice(document.querySelector("main")!, 1);
  twice(pause, 2);
  expect(calls("pause")).toHaveLength(1);
  // Try again stays in one account.
  emit({ ...adding, seq: 4, accountId: BO.id, keychainRefused: true, accounts: [ALEX, { ...BO, status: "unread" }] });
  twice(screen.getByRole("button", { name: "Try again" }), 1);
  emit({ ...bo, seq: 5 });
  twice(screen.getByRole("button", { name: "Pause bo-box" }), 2);
  expect(calls("pause")).toHaveLength(1);
});

test("an account whose sign-in is not read yet says so, and leaves a way to those that are read", async () => {
  const cara: AccountView = { ...BO, id: "aaaaaaaaaaaa", login: "cara", status: "starting" };
  const starting = { ...adding, starting: true, accountId: ALEX.id, accounts: [{ ...ALEX, status: "starting" as const }, { ...BO, status: "starting" as const }, cara] };
  show(starting);
  expect(await screen.findByText("InstaADE waits for the keychain to sign in alex.")).toBeTruthy();
  expect(screen.queryByRole("button")).toBeNull();
  emit({ ...starting, seq: 4, accounts: [starting.accounts[0], BO, cara] });
  expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual(["Switch to bo"]);
  await userEvent.click(screen.getByRole("button", { name: "Switch to bo" }));
  expect(calls("switch_account")).toEqual([{ account: BO.id }]);
});

test("a next step that came in the other account scrolls into view once, when that account shows", async () => {
  const seen: string[] = [];
  const original = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = function (this: HTMLElement) { seen.push(this.dataset.nextStep ?? "row"); };
  try {
    const step = { sandboxId: "m-bo", ade: "orca", alias: "instabox-bo-box", address: null, seen: null, kind: null, repo: null, cameIn: "orca" } as const;
    show(alex);
    await screen.findByText("alex-box");
    emit({ ...bo, nextSteps: [step] });
    expect(seen).toEqual(["m-bo:orca"]);
    emit({ ...alex, seq: 5 });
    emit({ ...bo, seq: 6, nextSteps: [step] });
    expect(seen).toHaveLength(1);
  } finally {
    Element.prototype.scrollIntoView = original;
  }
});

test("a switch there and back keeps an agent's sign-in, and a pick the storage did not take", async () => {
  localStorage.clear();
  const setItem = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("off"); });
  answers.agent_status = () => false;
  const plain = { ...alex, sandboxes: [{ ...alex.sandboxes[0], ades: [] }] };
  show(plain);
  await userEvent.click(await screen.findByRole("button", { name: /^Continue/ }));
  await userEvent.click(screen.getByText("alex-box"));
  await screen.findAllByText(/Claude Code/);
  await userEvent.click(screen.getByRole("button", { name: "Back to sandboxes" }));
  const list = document.querySelector("main .rows")!.textContent;
  expect(list).toContain("Claude Code");
  emit(bo);
  emit({ ...plain, seq: 9 });
  expect(screen.queryByText("Where do you code?")).toBeNull();
  expect(document.querySelector("main .rows")!.textContent).toBe(list);
  setItem.mockRestore();
});

test("the sign-in of a new account says the others stay, copies its link, and cancels", async () => {
  const writeText = vi.fn(() => Promise.resolve());
  const user = userEvent.setup();
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  show(alex);
  await screen.findByText("alex-box");
  emit(adding);
  expect(screen.getByText("Add another account. The others stay signed in.")).toBeTruthy();
  emit({ ...adding, accounts: [ALEX] });
  expect(screen.getByText("Add another account. The other one stays signed in.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Copy sign-in link" })).toBeNull();
  emit({ ...adding, seq: 4, signInCode: "ABCD-1234", signInUrl: "https://instabox.test/device?c=1" });
  await user.click(screen.getByRole("button", { name: "Copy sign-in link" }));
  expect(writeText).toHaveBeenCalledWith("https://instabox.test/device?c=1");
  expect(await screen.findByRole("button", { name: "Link copied" })).toBeTruthy();
  // Why the browser's account was refused shows on the same screen.
  emit({ ...adding, seq: 5, error: { kind: "other", message: "You are already signed in as alex here." } });
  expect(screen.getByText("You are already signed in as alex here.")).toBeTruthy();
  emit({ ...adding, seq: 6, accounts: [ALEX, { ...BO, status: "signedOut" }] });
  expect(screen.getByText("Add another account. The others stay as they are.")).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Cancel" }));
  expect(calls("cancel_add_account")).toHaveLength(1);
});

test("the only account can be removed too once its session ended, and nothing else can go there", async () => {
  const alone = { ...adding, accountId: ALEX.id, accounts: [{ ...ALEX, status: "signedOut" as const }] };
  show(alone);
  await userEvent.click(await screen.findByRole("button", { name: "Remove alex" }));
  expect(calls("sign_out")).toEqual([{ account: ALEX.id }]);
  // Nobody is here: there is only the sign-in, which moves under the pointer of a double click.
  emit({ ...alone, seq: 4, accounts: [] });
  fireEvent.click(screen.getByRole("button", { name: "Sign in with Google" }), { detail: 2 });
  expect(calls("sign_in")).toEqual([]);
  expect(screen.queryByRole("button", { name: /^(Remove|Cancel|Switch)/ })).toBeNull();
});

test("an account whose session ended offers its sign-in, the others, and its removal", async () => {
  show({ ...adding, accountId: ALEX.id, accounts: [{ ...ALEX, status: "signedOut" }, BO] });
  expect(await screen.findByText("You are signed out of alex.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Switch to bo" }));
  expect(calls("switch_account")).toEqual([{ account: BO.id }]);
  // With another account here, the first click only asks, until the popover loses the focus.
  await userEvent.click(screen.getByRole("button", { name: "Remove alex" }));
  act(() => void window.dispatchEvent(new Event("blur")));
  await userEvent.click(screen.getByRole("button", { name: "Remove alex" }));
  expect(calls("sign_out")).toEqual([]);
  await userEvent.click(screen.getByRole("button", { name: "Confirm remove alex" }));
  expect(calls("sign_out")).toEqual([{ account: ALEX.id }]);
});

test("a confirm button in Settings gives its row's room to the name, and lets go on blur", async () => {
  show(alex);
  await userEvent.click(await screen.findByRole("button", { name: /^Settings/ }));
  await userEvent.click(screen.getByRole("button", { name: "Sign out bo" }));
  expect(screen.queryByRole("button", { name: "Switch to bo" })).toBeNull();
  act(() => void window.dispatchEvent(new Event("blur")));
  expect(screen.getByRole("button", { name: "Switch to bo" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Sign out bo" })).toBeTruthy();
});

test("the keyboard goes on when a sign-in that was read again is back", async () => {
  const refused = { ...adding, accountId: ALEX.id, keychainRefused: true, accounts: [{ ...ALEX, status: "unread" as const }] };
  show(refused);
  (await screen.findByRole("button", { name: "Try again" })).focus();
  emit({ ...refused, seq: 4, starting: true, keychainRefused: false });
  emit({ ...alex, seq: 5, accounts: [ALEX] });
  expect(document.activeElement).toBe(screen.getByRole("combobox", { name: "Account alex" }));
});

test("a sign-in the keychain did not give is read again, and is not called signed out", async () => {
  show({ ...adding, accountId: ALEX.id, keychainRefused: true, accounts: [{ ...ALEX, status: "unread" }, BO] });
  expect(await screen.findByText("InstaADE needs the keychain to sign in alex. Unlock it or allow InstaADE, then try again.")).toBeTruthy();
  // A new sign-in comes second, and the saved one is not removed by a slip.
  const primary = () => screen.getAllByRole("button").filter((b) => b.classList.contains("primary")).map((b) => b.textContent);
  expect(primary()).toEqual(["Try again"]);
  expect(screen.queryByRole("button", { name: "Remove alex" })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Try again" }));
  expect(calls("read_sign_ins")).toHaveLength(1);
  // One account alone, which the server never named, and then its sign-in after the read.
  emit({ ...adding, seq: 4, accountId: ALEX.id, keychainRefused: true, accounts: [] });
  expect(screen.getByText("InstaADE needs the keychain to sign you in. Unlock it or allow InstaADE, then try again.")).toBeTruthy();
  emit({ ...adding, seq: 5, accountId: ALEX.id, accounts: [] });
  expect(primary()).toEqual(["Sign in with GitHub", "Sign in with Google"]);
  // In the list of an account that works.
  emit({ ...bo, seq: 6, accounts: [{ ...ALEX, status: "unread" }, BO, { ...ALEX, id: "aaaaaaaaaaaa", login: null, status: "unread" }] });
  await userEvent.click(switcher());
  expect(screen.getByRole("option", { name: "alex, needs the keychain" })).toBeTruthy();
  expect(screen.getByRole("option", { name: "Unknown account, needs the keychain" })).toBeTruthy();
});

test("the first sign-in on a computer shows no account and no Cancel", async () => {
  show({ ...adding, accounts: [] });
  expect(await screen.findByText("Run any ADE on an InstaBox Sandbox.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
  // Its browser has no other account to keep apart, so the code is all it shows.
  emit({ ...adding, seq: 4, accounts: [], signInCode: "ABCD-1234", signInUrl: "https://instabox.test/device?c=1" });
  expect(screen.getByText("ABCD-1234")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Copy sign-in link" })).toBeNull();
});
