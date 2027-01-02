import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import fixture from "./fixtures/state.json";
import { agentKey } from "./common";
import { clock, envError, parseEnv, when } from "./mac";
import { modeKey } from "./mode";
import type { AppState, GpuView, MacView, SandboxView } from "./types";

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
import { rowLine } from "./SandboxList";

const ahead = (hours: number) => new Date(Date.now() + hours * 3_600_000).toISOString();
const perMinute: MacView = {
  sizeName: "Mac", billing: "perMinute", hourUsd: null, minuteUsd: 0.02, minimumEndsAt: null, stopsAt: null, deletesAt: null,
  canCancel: false, queue: null, queueExpired: false, needsBilling: false,
};
const minimum = (over: Partial<MacView> = {}): MacView => ({
  ...perMinute, sizeName: "Mac Large", billing: "minimum", hourUsd: 0.5, minuteUsd: null, minimumEndsAt: ahead(5), ...over,
});
const offer = { ...fixture.mac, allowed: true };
const base = fixture.sandboxes[0] as SandboxView;
const mac = (m: Partial<MacView> = {}, over: Partial<SandboxView> = {}): SandboxView => ({
  ...base, id: "m", name: "mac-1", state: "running", size: "6 vCPU / 12 GB", free: false, connected: false, ades: [], t3Version: null,
  updatePending: false, desktopBehind: false, mac: { ...perMinute, ...m }, ...over,
});

async function show(sandboxes: SandboxView[], over: Partial<AppState> = {}) {
  const state: AppState = {
    ...(structuredClone(fixture) as AppState), progress: null, oldApp: null, error: null, update: null, t3Switch: null, nextSteps: [], github: [],
    tier: "pro", mac: offer, sandboxes, ...over,
  };
  invoke.mockImplementation((cmd: string) => Promise.resolve(cmd === "get_state" ? state : cmd === "agent_status" ? false : undefined));
  render(<App />);
  await screen.findByRole("button", { name: /New sandbox/ });
  return state;
}

/** An ADE list with all a Mac can have, and one it cannot, each on this computer. */
const ades = (["t3", "cmux", "herdr", "amp"] as const).map((id) => ({ ...(fixture as AppState).ades[0], id, name: { t3: "T3 Code", cmux: "cmux", herdr: "Herdr", amp: "Amp" }[id], version: "1" }));
const mode = (m: string) => localStorage.setItem(modeKey((fixture as AppState).login!), m);
const calls = (cmd: string) => invoke.mock.calls.filter((c) => c[0] === cmd).map((c) => c[1]);
const click = (name: string | RegExp, role = "button") => userEvent.click(screen.getByRole(role, { name }));
const button = (name: string | RegExp) => screen.getByRole("button", { name }) as HTMLButtonElement;
const row = (name: string) => screen.getByText(name).closest("li") as HTMLElement;
const menu = async (name: string) => {
  await click(`More actions for ${name}`);
  return within(screen.getByRole("menu")).getAllByRole("menuitem").map((b) => b.textContent);
};

beforeEach(() => {
  invoke.mockReset();
  localStorage.clear();
  mode("t3");
});
afterEach(cleanup);

describe("New sandbox", () => {
  const open = async (over: Partial<AppState> = {}, sandboxes: SandboxView[] = []) => {
    await show(sandboxes, over);
    await userEvent.click(screen.getAllByRole("button", { name: "New sandbox" })[0]);
  };

  test("without Macs, Windows or GPUs on offer, the form has Linux only", async () => {
    await open({ mac: null, windows: null, gpu: null });
    expect(screen.queryByText("System")).toBeNull();
    expect(button("Create sandbox").disabled).toBe(false);
  });

  test("a per-minute Mac sends its size, billing and variables, and no auto sleep", async () => {
    await open({}, [mac()]);
    await click("macOS");
    expect(screen.queryByLabelText("Auto sleep")).toBeNull();
    expect((screen.getByLabelText("Name") as HTMLInputElement).placeholder).toBe("mac-2");
    await click("Environment variables");
    await userEvent.type(screen.getByLabelText("Name of variable 1"), "API_URL");
    await userEvent.type(screen.getByLabelText("Value of variable 1"), "https://x.test");
    expect((screen.getByLabelText("Value of variable 1") as HTMLInputElement).type).toBe("password");
    await click("Create Mac");
    expect(calls("create_sandbox")).toEqual([
      { name: "mac-2", snapshotId: undefined, vcpus: 6, memMiB: 12288, ade: "t3", mac: { billing: "perMinute", env: { API_URL: "https://x.test" } } },
    ]);
  });

  test("the 24-hour minimum must be accepted, again once the price changes", async () => {
    await open();
    await click("macOS");
    await click(/24-hour minimum/);
    expect(button("Create Mac").disabled).toBe(true);
    await userEvent.click(screen.getByRole("checkbox", { name: /I accept the \$6\.00 minimum/ }));
    expect(button("Create Mac").disabled).toBe(false);
    await click(/^Mac Large/);
    expect(button("Create Mac").disabled).toBe(true);
    await userEvent.click(screen.getByRole("checkbox", { name: /I accept the \$12\.00 minimum/ }));
    await click("Create Mac");
    expect(calls("create_sandbox")).toMatchObject([{ vcpus: 12, memMiB: 24576, mac: { billing: "minimum", env: {} } }]);
  });

  test("a snapshot of a Mac Large creates only a Mac Large", async () => {
    await open({ mac: { ...offer, snapshots: [{ id: "big", name: "xcode", largeOnly: true }] } });
    await click("macOS");
    await click("My snapshot");
    expect(button(/^Mac 6 vCPU|^Mac6 vCPU/).disabled).toBe(true);
    await click("Create Mac");
    expect(calls("create_sandbox")).toMatchObject([{ snapshotId: "big", vcpus: 12 }]);
  });

  test("an accepted minimum does not accept the higher one a snapshot brings", async () => {
    await open({ mac: { ...offer, snapshots: [{ id: "small", name: "web", largeOnly: false }, { id: "big", name: "xcode", largeOnly: true }] } });
    await click("macOS");
    await click(/24-hour minimum/);
    await userEvent.click(screen.getByRole("checkbox", { name: /I accept the \$6\.00 minimum/ }));
    await click("My snapshot");
    expect(button("Create Mac").disabled).toBe(false);
    await userEvent.selectOptions(screen.getByLabelText("Snapshot"), "big");
    expect((screen.getByRole("checkbox", { name: /I accept the \$12\.00 minimum/ }) as HTMLInputElement).checked).toBe(false);
    expect(button("Create Mac").disabled).toBe(true);
  });

  test("the free plan says that Macs need Pro, and creates none", async () => {
    await open({ tier: "free", mac: { ...offer, allowed: false } });
    await click("macOS");
    expect(screen.getByText("Macs need the Pro plan")).toBeTruthy();
    expect(button("Create Mac").disabled).toBe(true);
    await click("See plans");
    expect(calls("open_url")).toEqual([{ url: "https://instabox.sh/pricing" }]);
  });

  test("an ADE that does not work with Macs is not set up, and the form says so", async () => {
    mode("cmux");
    await open();
    await click("macOS");
    expect(screen.getByText(/cmux does not work with Macs yet/)).toBeTruthy();
    await click("Create Mac");
    expect(calls("create_sandbox")).toMatchObject([{ ade: undefined }]);
  });

  test.each([["herdr", "Herdr"], ["amp", "Amp"]])("%s is set up on a new Mac", async (id, name) => {
    mode(id);
    await open({ ades });
    await click("macOS");
    expect(screen.getByText(new RegExp(`Installs ${name} on the sandbox\\. Then it opens in`))).toBeTruthy();
    await click("Create Mac");
    expect(calls("create_sandbox")).toMatchObject([{ ade: id }]);
  });

  test("a pasted .env file fills the rows, and a wrong name blocks the create", async () => {
    await open();
    await click("macOS");
    await click("Environment variables");
    fireEvent.paste(screen.getByLabelText("Name of variable 1"), { clipboardData: { getData: () => "# keys\nexport A=1\nB='two words'\nA=3\n" } });
    expect((screen.getByLabelText("Name of variable 1") as HTMLInputElement).value).toBe("B");
    expect((screen.getByLabelText("Value of variable 2") as HTMLInputElement).value).toBe("3");
    await click("Add variable");
    await userEvent.type(screen.getByLabelText("Name of variable 3"), "1X");
    expect(screen.getByRole("alert").textContent).toContain("1X is not a valid name");
    expect(button("Create Mac").disabled).toBe(true);
    await click("Remove variable 3");
    await click("Create Mac");
    expect(calls("create_sandbox")).toMatchObject([{ mac: { env: { A: "3", B: "two words" } } }]);
  });
});

describe("the list", () => {
  test("a Mac stops and starts, and has no pause, resize or auto sleep", async () => {
    await show([mac(), mac({}, { id: "n", name: "mac-2", state: "stopped" })]);
    await click("Stop mac-1");
    expect(calls("stop_mac")).toEqual([{ id: "m", now: true }]);
    await click("Start mac-2");
    expect(calls("start_mac")).toEqual([{ id: "n", billing: undefined }]);
    expect(calls("pause").concat(calls("resume"))).toEqual([]);
    expect(await menu("mac-1")).toEqual(["Install T3 Code", "Stop", "Open desktop", "Copy SSH command", "Open in Terminal", "Delete sandbox"]);
  });

  test("the details of a Mac offer Herdr and Amp when this computer can open them", async () => {
    await show([mac()], { ades });
    await userEvent.click(screen.getByText("mac-1"));
    const chips = within(screen.getByLabelText("Connect another ADE")).getAllByRole("button");
    expect(chips.map((b) => b.textContent)).toEqual(["T3 Code", "Herdr", "Amp"]);
    await userEvent.click(chips[1]);
    expect(calls("connect_sandbox")).toEqual([{ id: "m", ade: "herdr" }]);
  });

  test("a Mac in line shows its place, and can leave", async () => {
    await show([mac({ queue: { position: 2 } }, { state: "stopped" })]);
    expect(within(row("mac-1")).getByText("Waiting for a Mac")).toBeTruthy();
    expect(within(row("mac-1")).getByText("#2 in line · starts by itself")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Start mac-1" })).toBeNull();
    await click("Leave queue");
    expect(calls("leave_queue")).toEqual([{ id: "m" }]);
  });

  test("a scheduled stop shows when, and can be cancelled", async () => {
    const end = ahead(5);
    await show([mac(minimum({ minimumEndsAt: end, stopsAt: end, canCancel: true }))]);
    expect(within(row("mac-1")).getByText(`Stops ${when(end)}`)).toBeTruthy();
    await click("Cancel stop");
    expect(calls("cancel_mac_schedule")).toEqual([{ id: "m" }]);
  });

  test("only the ADEs that work with Macs are offered on one, and only while it runs", async () => {
    await show([mac({}, { state: "stopped" })]);
    expect((within(row("mac-1")).getByRole("button", { name: "Connect" }) as HTMLButtonElement).disabled).toBe(true);
    cleanup();
    mode("cmux");
    await show([mac()]);
    expect(within(row("mac-1")).queryByRole("button", { name: "Connect" })).toBeNull();
    expect((await menu("mac-1"))[0]).toBe("Stop");
    // Nor does another line take the place of the ADE's.
    const signedOut = { [agentKey("m", "claude")]: false };
    const state = { ...(fixture as AppState), progress: null };
    expect(rowLine(mac(), state, signedOut, "instabox")?.kind).toBe("agent");
    expect(rowLine(mac(), state, signedOut, "cmux")).toBeNull();
  });
});

describe("billing questions", () => {
  test("a stop inside the minimum asks when, and schedules it by default", async () => {
    const m = minimum();
    await show([mac(m)]);
    await click("Stop mac-1");
    const dialog = screen.getByRole("dialog", { name: "Stop mac-1?" });
    expect(dialog.textContent).toContain(`Its 24-hour minimum ends ${when(m.minimumEndsAt!)}. You pay the $12.00 either way.`);
    expect(calls("stop_mac")).toEqual([]);
    await click("Schedule stop");
    expect(calls("stop_mac")).toEqual([{ id: "m", now: false }]);
    expect(screen.queryByRole("dialog")).toBeNull();
    await click("Stop mac-1");
    await click(/^Stop now/, "radio");
    await click("Stop now");
    expect(calls("stop_mac")[1]).toEqual({ id: "m", now: true });
  });

  test("a delete inside the minimum asks too, in place of the second click", async () => {
    await show([mac(minimum())]);
    await menu("mac-1");
    await click("Delete sandbox", "menuitem");
    expect(screen.getByRole("dialog", { name: "Delete mac-1?" })).toBeTruthy();
    await click("Schedule delete");
    expect(calls("delete_mac_at_minimum")).toEqual([{ id: "m" }]);
    expect(calls("delete")).toEqual([]);
    await menu("mac-1");
    await click("Delete sandbox", "menuitem");
    await click(/^Delete now/, "radio");
    await click("Delete now");
    expect(calls("delete")).toEqual([{ id: "m" }]);
  });

  test("a delete date set elsewhere does not take the end of the minimum away", async () => {
    await show([mac(minimum({ deletesAt: ahead(300) }))]);
    await click("Stop mac-1");
    await click("Schedule stop");
    expect(calls("stop_mac")).toEqual([{ id: "m", now: false }]);
    cleanup();
    // Nor does it hide the stop that is scheduled for that end.
    const end = ahead(5);
    await show([mac(minimum({ minimumEndsAt: end, stopsAt: end, deletesAt: ahead(300), canCancel: true }))]);
    await click("Stop mac-1");
    expect(screen.getByRole("dialog").textContent).toContain(`It already stops ${when(end)}.`);
    await click("Cancel");
    await menu("mac-1");
    await click("Delete sandbox", "menuitem");
    await click("Schedule delete");
    expect(calls("delete_mac_at_minimum")).toEqual([{ id: "m" }]);
  });

  test("a start whose billing is open asks how it is paid", async () => {
    await show([mac({ billing: "minimum", minuteUsd: null, needsBilling: true }, { state: "stopped" })]);
    await click("Start mac-1");
    expect(screen.getByText(/\$0\.25 an hour\. You pay at least \$6\.00/)).toBeTruthy();
    await click(/^24-hour minimum/, "radio");
    await click("Start Mac");
    expect(calls("start_mac")).toEqual([{ id: "m", billing: "minimum" }]);
  });

  test("a start of a size without a per-minute price offers only the minimum", async () => {
    const sizes = offer.sizes.map((z) => ({ ...z, minuteUsd: null }));
    await show([mac({ billing: "minimum", minuteUsd: null, needsBilling: true }, { state: "stopped" })], { mac: { ...offer, sizes } });
    await click("Start mac-1");
    expect(screen.queryByRole("radio", { name: /^Per minute/ })).toBeNull();
    await click("Start Mac");
    expect(calls("start_mac")).toEqual([{ id: "m", billing: "minimum" }]);
  });

  test("a start without a price on offer cannot go ahead", async () => {
    await show([mac({ needsBilling: true }, { state: "stopped" })], { mac: null });
    await click("Start mac-1");
    expect(screen.getByText(/price is not available/)).toBeTruthy();
    expect(button("Start Mac").disabled).toBe(true);
  });

  test("while a question is open, what is behind it takes no focus", async () => {
    await show([mac(minimum())]);
    await click("Stop mac-1");
    expect(row("mac-1").closest("[inert]")).toBeTruthy();
    expect(screen.getByRole("dialog").closest("[inert]")).toBeNull();
    await userEvent.keyboard("{Escape}");
    expect(document.querySelector("[inert]")).toBeNull();
  });

  test("Escape closes the question and not the popover, and a Mac that is gone takes it along", async () => {
    const state = await show([mac(minimum())]);
    await click("Stop mac-1");
    await userEvent.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(calls("hide_popover")).toEqual([]);
    expect(calls("stop_mac")).toEqual([]);
    await click("Stop mac-1");
    act(() => emit({ ...state, sandboxes: [] }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });
});

describe("details", () => {
  test("a Mac shows its size, price and desktop, and no auto sleep", async () => {
    const m = minimum();
    await show([mac(m, { size: "12 vCPU / 24 GB" })]);
    await userEvent.click(screen.getByText("mac-1"));
    expect(screen.getByText("Mac Large · 12 vCPU / 24 GB")).toBeTruthy();
    expect(screen.getByText(`$0.50 an hour · minimum ends ${clock(m.minimumEndsAt!)}`)).toBeTruthy();
    expect(screen.queryByLabelText("Auto sleep")).toBeNull();
    expect(screen.queryByLabelText("Size")).toBeNull();
    await click("Open desktop");
    expect(calls("open_url")).toEqual([{ url: "https://dashboard.instabox.sh/machines?open=m&tab=computer&mode=desktop" }]);
    await click("Stop");
    expect(screen.getByRole("dialog", { name: "Stop mac-1?" })).toBeTruthy();
  });
});

describe("GPU", () => {
  const offered = fixture.gpu.choices;
  const metal = { ...offered[0], gpu: "rtx4090", name: "RTX 4090", hourUsd: 0.59, stops: true };
  const gpu = { ...fixture.gpu, allowed: true, choices: [...offered, metal] };
  const box = (over: Partial<SandboxView> = {}, g: Partial<GpuView> = {}): SandboxView => ({
    ...mac({}, { id: "x", name: "gpu-1", size: "7 vCPU / 24 GB" }), mac: null, gpu: { name: "T4", stops: false, queue: null, queueExpired: false, ...g }, ...over,
  });
  const open = async (over: Partial<AppState> = {}) => {
    await show([box()], { gpu, ...over });
    await userEvent.click(screen.getAllByRole("button", { name: "New sandbox" })[0]);
    await click("GPU");
  };
  const pick = (label: string, value: string) => userEvent.selectOptions(screen.getByLabelText(label), value);

  test("a new one sends its GPU with the size that comes with it", async () => {
    await open();
    expect(screen.getByRole("option", { name: "2 × T4 · $0.98 an hour" })).toBeTruthy();
    await pick("GPU", "t4:2");
    await click("Create sandbox");
    expect(calls("create_sandbox")).toEqual([
      { name: "gpu-2", snapshotId: undefined, vcpus: 14, memMiB: 49152, autoSuspendAfterSeconds: 1800, ade: "t3", gpu: "t4:2" },
    ]);
  });

  test("the form says which GPU stops in place of pausing", async () => {
    await open();
    expect(screen.queryByText(/cannot pause/)).toBeNull();
    await pick("GPU", "rtx4090");
    expect(screen.getByText(/It cannot pause/)).toBeTruthy();
  });

  test("a snapshot keeps its GPU type, and brings its count in place of an earlier pick", async () => {
    await open();
    await pick("GPU", "rtx4090");
    await click("My snapshot");
    expect(screen.queryByRole("option", { name: /RTX 4090/ })).toBeNull();
    await click("Create sandbox");
    expect(calls("create_sandbox")).toMatchObject([{ snapshotId: "s7", gpu: "t4:2", vcpus: 14 }]);
  });

  test("a size picked for one GPU does not come back with it", async () => {
    const sizes = [offered[0].sizes[0], { label: "44 vCPU / 144 GB", vcpus: 44, memMiB: 147456 }];
    await open({ gpu: { ...gpu, choices: [{ ...metal, sizes }, ...offered] } });
    await pick("GPU", "rtx4090");
    await click("44 vCPU / 144 GB");
    await pick("GPU", "t4:2");
    await pick("GPU", "rtx4090");
    expect(screen.getByRole("button", { name: sizes[0].label }).getAttribute("aria-pressed")).toBe("true");
  });

  test("the GPU does not follow to Linux", async () => {
    await open();
    await click("Linux");
    await click("Create sandbox");
    expect(calls("create_sandbox")[0].gpu).toBeUndefined();
  });

  test("a plan without GPUs creates none", async () => {
    await open({ tier: "free", gpu: { ...gpu, allowed: false } });
    expect(screen.getByText("GPUs need the Pro plan")).toBeTruthy();
    expect(button("Create sandbox").disabled).toBe(true);
  });

  test("Paradev is not set up on one, and the form says so", async () => {
    mode("paradev");
    await open({ ades: [{ ...(fixture as AppState).ades[0], id: "paradev", name: "Paradev" }] });
    expect(screen.getByText(/^Paradev does not work with GPU sandboxes yet/)).toBeTruthy();
    await click("Create sandbox");
    expect(calls("create_sandbox")[0].ade).toBeUndefined();
  });

  test("in an ADE it cannot have, its row has no line in place of the ADE's", () => {
    const signedOut = { [agentKey("x", "claude")]: false };
    const state = { ...(fixture as AppState), progress: null };
    expect(rowLine(box(), state, signedOut, "instabox")?.kind).toBe("agent");
    expect(rowLine(box(), state, signedOut, "paradev")).toBeNull();
  });

  test("an ADE is not installed on one that is pausing", async () => {
    await show([box({ state: "pausing", ades: [] })], { gpu });
    await userEvent.click(screen.getByText("gpu-1"));
    expect(button("Install T3 Code").disabled).toBe(true);
  });

  test("one that can pause does, and has no resize", async () => {
    await show([box()], { gpu });
    const items = await menu("gpu-1");
    expect(items).toContain("Pause");
    expect(items.join()).not.toMatch(/Resize|desktop/);
  });

  test("one that cannot pause stops and starts", async () => {
    await show([box({}, { stops: true })], { gpu });
    await click("Stop gpu-1");
    expect(calls("pause")).toEqual([{ id: "x" }]);
    act(() => emit({ ...(structuredClone(fixture) as AppState), progress: null, sandboxes: [box({ state: "stopped" }, { stops: true })] }));
    await click("Start gpu-1");
    expect(calls("resume")).toEqual([{ id: "x" }]);
  });

  test("one in line shows its place, can leave, and opens nowhere yet", async () => {
    await show([box({ state: "stopped" }, { queue: { position: 2 } })], { gpu });
    expect(within(row("gpu-1")).getByText("Waiting for a GPU")).toBeTruthy();
    expect(within(row("gpu-1")).getByText("#2 in line · starts by itself")).toBeTruthy();
    expect(await menu("gpu-1")).not.toContain("Resume");
    expect((screen.getByRole("menuitem", { name: /T3 Code$/ }) as HTMLButtonElement).disabled).toBe(true);
    await userEvent.click(within(row("gpu-1")).getByRole("button", { name: "Leave queue" }));
    expect(calls("leave_queue")).toEqual([{ id: "x" }]);
  });

  test("its details show the GPU and that no GPU came free", async () => {
    await show([box({ state: "stopped" }, { queueExpired: true })], { gpu });
    await userEvent.click(screen.getByText("gpu-1"));
    expect(screen.getByText("T4 · 7 vCPU / 24 GB")).toBeTruthy();
    expect(screen.getByText("No GPU came free. Resume it to wait in line again.")).toBeTruthy();
    expect(screen.queryByLabelText("Size")).toBeNull();
    expect(screen.getByLabelText("Auto sleep")).toBeTruthy();
  });
});

describe("Windows", () => {
  const windows = { ...fixture.windows, allowed: true };
  const win = { ...mac({}, { id: "w", name: "win-1", size: "4 vCPU / 8 GB" }), mac: null, windows: true };
  const open = async (over: Partial<AppState> = {}) => {
    await show([win], { windows, ...over });
    await userEvent.click(screen.getAllByRole("button", { name: "New sandbox" })[0]);
    await click("Windows");
  };

  test("a new one has its own sizes and license price, and sleeps like Linux", async () => {
    await open();
    expect(screen.getByText(/Windows license: \$0\.16 an hour/)).toBeTruthy();
    await click("16 vCPU / 32 GB");
    expect(screen.getByText(/Windows license: \$0\.64 an hour/)).toBeTruthy();
    await click("Create sandbox");
    expect(calls("create_sandbox")).toEqual([
      { name: "win-2", snapshotId: undefined, vcpus: 16, memMiB: 32768, autoSuspendAfterSeconds: 1800, ade: "t3", windows: true },
    ]);
  });

  test("a snapshot picked for Linux does not follow to Windows, which offers its own", async () => {
    await open();
    await click("Linux");
    await click("My snapshot");
    await click("Windows");
    expect(button("Windows Server 2025").getAttribute("aria-pressed")).toBe("true");
    // This one has the size it was saved with, and no other.
    await click("16 vCPU / 32 GB");
    await click("My snapshot");
    expect(screen.getAllByRole("button", { name: /vCPU/ }).map((b) => b.textContent)).toEqual(["8 vCPU / 16 GB"]);
    await click("Create sandbox");
    expect(calls("create_sandbox")).toMatchObject([{ snapshotId: "s6", windows: true, vcpus: 8, memMiB: 16384 }]);
  });

  test("a plan without Windows creates none", async () => {
    await open({ tier: "free", windows: { ...windows, allowed: false } });
    expect(screen.getByText("Windows needs the Pro plan")).toBeTruthy();
    expect(button("Create sandbox").disabled).toBe(true);
  });

  test("an ADE that does not work with Windows is not set up", async () => {
    mode("cmux");
    await open();
    expect(screen.getByText(/^cmux does not work with Windows yet/)).toBeTruthy();
    await click("Create sandbox");
    expect(calls("create_sandbox")[0].ade).toBeUndefined();
  });

  test("its menu has the power of Linux and a desktop, and resizes to Windows' sizes", async () => {
    await show([win], { windows });
    expect(await menu("win-1")).toEqual(expect.arrayContaining(["Open desktop", "Pause"]));
    await userEvent.click(screen.getByRole("menuitem", { name: /^Resize/ }));
    await click("8 vCPU / 16 GB", "menuitemradio");
    expect(screen.queryByText("2 vCPU / 4 GB")).toBeNull();
    expect(calls("resize")).toEqual([{ id: "w", vcpus: 8, memMiB: 16384 }]);
  });
});

describe("parseEnv", () => {
  test("reads quotes, comments and export as a .env file has them", () => {
    expect(parseEnv('A=1 # one\nB="a\\nb # not a comment"\n\n#C=3\nexport D=\'x "y"\'\nE=\nF=a=b#c\r\nnot a line')).toEqual([
      { name: "A", value: "1" },
      { name: "B", value: "a\nb # not a comment" },
      { name: "D", value: 'x "y"' },
      { name: "E", value: "" },
      { name: "F", value: "a=b#c" },
    ]);
    expect(parseEnv("just a name")).toEqual([]);
    // Text after the closing quote is not dropped.
    expect(parseEnv('A="x"y\nB=\'x\'y # z\nC="x" # y\r\nD=\'x\'#y')).toEqual([
      { name: "A", value: '"x"y' },
      { name: "B", value: "'x'y" },
      { name: "C", value: "x" },
      { name: "D", value: "x" },
    ]);
  });

  test("keeps a name the API refuses, for the form to say so", () => {
    const rows = parseEnv("A=1\n  # X-Y=0\nAPI-KEY=k\nexport 2FA = on\nMY VAR=v\n=none");
    expect(rows).toEqual([
      { name: "A", value: "1" },
      { name: "API-KEY", value: "k" },
      { name: "2FA", value: "on" },
      { name: "MY VAR", value: "v" },
    ]);
    expect(envError(rows)).toContain("API-KEY is not a valid name");
  });

  test("an empty row does not count, and a value without a name or a name twice does", () => {
    expect(envError([{ name: "", value: "" }])).toBeNull();
    expect(envError([{ name: "", value: "x" }])).toBe("Give each variable a name.");
    expect(envError([{ name: "A", value: "" }, { name: "A", value: "x" }])).toBe("A is there twice.");
  });
});
