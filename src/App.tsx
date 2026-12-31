import { useCallback, useEffect, useRef, useState } from "react";
import type { Dispatch, MouseEvent, RefObject, SetStateAction } from "react";
import { StartingExits } from "./Accounts";
import { adeSwitched, connectSandbox, createSandbox, deleteSandbox, getState, hidePopover, onState, openInAde, openRepo, orbsRefresh, setScreen, toErrorView } from "./api";
import AdePicker from "./AdePicker";
import AmpOrbs, { OrbSandboxDetails, orbsProvider } from "./AmpOrbs";
import type { Mode } from "./ades";
import { agentKey, focusLost } from "./common";
import type { AgentCache, OnAgentStatus } from "./common";
import Details from "./Details";
import ErrorNotice from "./ErrorNotice";
import AppBackground from "./hero/AppBackground";
import { Back } from "./icons";
import MainHeader from "./MainHeader";
import { useMode, useTip } from "./mode";
import NewSandbox from "./NewSandbox";
import { stepKey } from "./NextSteps";
import type { CreateArgs } from "./NewSandbox";
import OldAppNotice from "./OldAppNotice";
import RepoPicker from "./RepoPicker";
import SandboxList from "./SandboxList";
import type { PendingCreate } from "./SandboxList";
import SandboxMenu from "./SandboxMenu";
import Settings from "./Settings";
import Setup from "./Setup";
import T3SwitchGuide from "./T3SwitchGuide";
import type { AdeId, AppState, ErrorView, SandboxView } from "./types";

/** repos: the repo picker of Paradev's repo step on sandbox `id`, opened from the list or its details (`from`). */
type View =
  | { name: "list" }
  | { name: "new" }
  | { name: "settings" }
  | { name: "orbs" }
  | { name: "details"; id: string }
  | { name: "repos"; id: string; from: "list" | "details" };
type Menu = { id: string; anchor: HTMLElement } | null;

const sameError = (a: ErrorView | null | undefined, b: ErrorView | null | undefined) =>
  !!a && !!b && a.kind === b.kind && a.message === b.message;

export const SSH_COPIED = "SSH command copied";
/** How often the app reads the Amp orbs provider's status while it runs: twice a day. */
const ORBS_CHECK_MS = 12 * 3_600_000;
/** T3 Code keeps a deleted sandbox it paired with, and has no way for InstaADE to remove it. */
export const t3Leftover = (name: string) => `T3 Code still lists ${name}. In T3 Code, open Settings → Environments and remove it.`;

/**
 * The state from the back end, on the screen of its account. Each account has a screen of its own
 * (`key`): a switch starts the other account on its list, and an answer for a screen that is gone,
 * such as a failed Resume of the account before, changes nothing on this one. What must outlast a
 * switch there and back is kept here, by account, login or sandbox.
 *
 * `showHero`: the browser preview's original hero layout (`?layout=hero`).
 */
export default function App({ showHero = false }: { showHero?: boolean }) {
  const [state, setState] = useState<AppState | null>(null);
  // The last create of each account, by account, so its row has its name again after a switch
  // there and back.
  const [creates, setCreates] = useState<Record<string, PendingCreate>>({});
  const [agents, setAgents] = useState<AgentCache>({});
  const picker = useMode(state);
  const tip = useTip(state?.login ?? null);
  const stepsSeen = useRef<StepsSeen>({});

  useEffect(() => {
    let off: (() => void) | undefined;
    let gone = false;
    // A state that comes late, such as one from before a switch, is dropped.
    const take = (s: AppState) => setState((cur) => (cur && s.seq < cur.seq ? cur : s));
    onState(take).then((u) => (gone ? u() : (off = u)));
    getState().then((s) => setState((cur) => cur ?? s), () => {});
    return () => {
      gone = true;
      off?.();
    };
  }, []);

  const account = state?.accountId ?? "";
  // The control the user switched with went with its screen. The keyboard goes on from the account
  // button of the new screen, from the first button of a sign-in, or from the picked ADE where
  // that is asked for.
  // A screen that reads a sign-in has nothing to focus, so the keyboard goes on once it is back.
  const starting = !!state?.starting;
  const last = useRef({ account, starting });
  const settled = useRef(false);
  useEffect(() => {
    const was = last.current;
    const switched = was.account !== "" && was.account !== account;
    const back = settled.current && was.starting && !starting;
    last.current = { account, starting };
    if (account && !starting) settled.current = true;
    if ((switched || back) && focusLost()) {
      const next = document.querySelector<HTMLElement>(".account-picker, .setup .sign-in button, .pick-ade-list [aria-checked='true']");
      // The ADE that is picked may be at the end of a list: its question stays in view.
      next?.focus({ preventScroll: true });
    }
  }, [account, starting]);

  return (
    <Popover
      key={account}
      state={state}
      pending={creates[account] ?? null}
      onPending={(create) => setCreates((all) => ({ ...all, [account]: create }))}
      agents={agents}
      setAgents={setAgents}
      picker={picker}
      tip={tip}
      stepsSeen={stepsSeen}
      showHero={showHero}
    />
  );
}

/** The next steps the screen of each account showed already, by account. */
type StepsSeen = Record<string, Set<string>>;

interface PopoverProps {
  state: AppState | null;
  pending: PendingCreate | null;
  onPending: (create: PendingCreate) => void;
  agents: AgentCache;
  setAgents: Dispatch<SetStateAction<AgentCache>>;
  picker: ReturnType<typeof useMode>;
  tip: ReturnType<typeof useTip>;
  stepsSeen: RefObject<StepsSeen>;
  showHero: boolean;
}

function Popover({ state, pending, onPending, agents, setAgents, picker, tip, stepsSeen, showHero }: PopoverProps) {
  const [view, setView] = useState<View>({ name: "list" });
  // The error of the last rejected command. state.error covers the rest.
  const [failure, setFailure] = useState<ErrorView | null>(null);
  // A one-time message, such as "SSH command copied"; the next command or screen change clears
  // it. What the user does next in an ADE is not one: it stays in state.nextSteps.
  const [notice, setNotice] = useState<string | null>(null);
  const [menu, setMenu] = useState<Menu>(null);
  const [switcher, setSwitcher] = useState(false);
  const root = useRef<HTMLElement>(null);
  const accountId = state?.accountId ?? "";
  const { mode, ask, choose } = picker;

  // The second click of a double click may land here when the first one, such as a switch, brought
  // this screen. It was not meant for what is under it now.
  const clicked = useRef(false);
  const onClickCapture = (e: MouseEvent) => {
    if (e.detail > 1 && !clicked.current) {
      e.preventDefault();
      e.stopPropagation();
    } else clicked.current = true;
  };
  useEffect(() => {
    clicked.current = false;
  }, [state?.starting, state?.signedIn, state?.accounts.length]);

  // Escape hides the popover, as a click elsewhere does, also while a new next step holds it
  // open. An open menu or dialog takes Escape first; on the sign-in screen, none shows.
  const signInShows = !state?.signedIn || (failure ?? state.error)?.kind === "signedOut";
  const escapeTaken = !signInShows && (!!menu || switcher || !!state?.t3Switch);
  useEffect(() => {
    if (escapeTaken) return;
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      hidePopover().catch(() => {});
    };
    document.addEventListener("keydown", key);
    return () => document.removeEventListener("keydown", key);
  }, [escapeTaken]);

  // Read the Amp orbs provider's status when it shows up, and twice a day. A read in the last
  // 30 days of its instabox key renews the key, so the key renews while InstaADE runs.
  const orbsProviderId = state ? orbsProvider(state)?.id : undefined;
  useEffect(() => {
    if (!orbsProviderId) return;
    const check = () => void orbsRefresh(accountId).catch(() => {});
    check();
    const t = setInterval(check, ORBS_CHECK_MS);
    return () => clearInterval(t);
  }, [orbsProviderId, accountId]);

  // A new step holds the popover open only while the screen shows it: the list every step, a
  // sandbox's details its own, other screens none, and each only in the picked ADE or the one
  // it came in (`ades.stepShows`). The back end hears of each screen and pick.
  const pickedAde = mode === "instabox" ? null : mode;
  useEffect(() => {
    if (!accountId) return;
    setScreen(accountId, view.name === "list", view.name === "details" ? view.id : null, pickedAde).catch(() => {});
  }, [view, pickedAde, accountId]);

  // The sandbox a create makes scrolls into view, since the list keeps the API's order, which
  // puts it last: its pending row at once, its own row once listed, and again each time the
  // list shows while the create runs. A step of the progress does not scroll, so the user can
  // scroll away. A create with no ADE can end before its sandbox is listed: its id waits for
  // the row. This runs before the next step's scroll below, so a new step on the row wins.
  const made = useRef<string | null>(null);
  const madeShown = useRef<string | null>(null);
  useEffect(() => {
    if (!state) return;
    const p = state.progress?.kind === "create" ? state.progress : null;
    if (p?.machineId) made.current = p.machineId;
    const rows = root.current?.querySelector(".rows");
    if (!rows) {
      madeShown.current = null;
      return;
    }
    const id = p ? p.machineId : made.current;
    const listed = !!id && state.sandboxes.some((s) => s.id === id);
    const key = listed ? `row:${id}` : p ? "pending" : null;
    if (!key) return;
    if (key !== madeShown.current) {
      const row = listed
        ? [...rows.querySelectorAll<HTMLElement>("[data-sandbox]")].find((r) => r.dataset.sandbox === id)
        : rows.querySelector(".row.pending");
      if (!row) return;
      madeShown.current = key;
      row.scrollIntoView?.({ block: "nearest" });
    }
    if (!p) made.current = null;
  }, [state, view, mode]);

  // A next step that just came scrolls into view, such as one on a row far down the list,
  // once it is on the screen: a step that came while another screen showed waits for the
  // list, and one that came in an account the popover did not show for its screen. Steps that
  // were there already do not, so going back from a sandbox's details, or picking an ADE again,
  // keeps the list where it was.
  useEffect(() => {
    if (!state) return;
    const keys = state.nextSteps.map(stepKey);
    const all = stepsSeen.current;
    // On the first screen after the launch, the steps were there already, so they count as seen.
    all[accountId] ??= new Set(Object.keys(all).length ? [] : keys);
    const seen = all[accountId];
    // A step that went and comes back is new again.
    for (const k of seen) if (!keys.includes(k)) seen.delete(k);
    const shown = keys.flatMap((k) => {
      const block = seen.has(k) ? null : root.current?.querySelector(`[data-next-step="${k}"]`);
      return block ? [{ k, block }] : [];
    });
    for (const { k } of shown) seen.add(k);
    shown[0]?.block.scrollIntoView?.({ block: "nearest" });
  }, [state, view, mode, accountId, stepsSeen]);

  const run = useCallback((f: () => Promise<unknown>) => {
    setFailure(null);
    setNotice(null);
    return f().then(
      () => true,
      (e) => {
        setFailure(toErrorView(e));
        return false;
      },
    );
  }, []);

  const onAgentStatus: OnAgentStatus = useCallback((id, agent, signedIn) => {
    const k = agentKey(id, agent);
    setAgents((c) => {
      if (signedIn === null) {
        if (!(k in c)) return c;
        const next = { ...c };
        delete next[k];
        return next;
      }
      return c[k] === signedIn ? c : { ...c, [k]: signedIn };
    });
  }, [setAgents]);

  const closeMenu = useCallback(() => setMenu(null), []);
  // Opening the switcher shows what the tip says, so the tip is done. Stable, since the open
  // menu sets its listeners up again on each new one.
  const dismissTip = tip.dismiss;
  const openSwitcher = useCallback(
    (open: boolean) => {
      if (open) dismissTip();
      setSwitcher(open);
    },
    [dismissTip],
  );

  // A sandbox that is gone takes its details, its repo picker and its menu with it.
  const has = (id: string) => !!state?.sandboxes.some((s) => s.id === id);
  const detailsGone = !!state && (view.name === "details" || view.name === "repos") && !has(view.id);
  const menuGone = !!state && !!menu && !has(menu.id);
  useEffect(() => {
    if (detailsGone) setView({ name: "list" });
  }, [detailsGone]);
  useEffect(() => {
    if (menuGone) setMenu(null);
  }, [menuGone]);

  // Until the back end has read the saved sign-in, such as at the restart after an update, the
  // popover stays empty: signedIn is not known yet, so the sign-in would flash. An account whose
  // sign-in takes long, such as while the keychain asks the user, says so and leaves a way to the
  // others.
  if (!state || state.starting) {
    return (
      <main className="popover" ref={root} onClickCapture={onClickCapture}>
        {state && <StartingExits state={state} run={run} />}
      </main>
    );
  }

  const error = failure ?? state.error;
  const signedOut = !state.signedIn || error?.kind === "signedOut";
  // Sign-in is a screen of its own, and so is the picker that asks once where the user codes.
  const needSetup = signedOut;
  const picking = !needSetup && ask;
  const current: View = detailsGone ? { name: "list" } : view;
  const sandbox = current.name === "details" || current.name === "repos" ? state.sandboxes.find((s) => s.id === current.id) : undefined;

  // The back end sets progress.error and state.error together, and the failed command rejects
  // with it too. The progress line shows it with Retry, so the banner hides when it is the same.
  const p = state.progress;
  const pe = p?.error;
  const progressShown =
    !needSetup && !picking && p !== null && (current.name === "list" || current.name === "new" || (current.name === "details" && p.machineId === current.id));
  const progressOwnsError = progressShown && sameError(pe, error);

  const go = (v: View) => {
    setFailure(null);
    setNotice(null);
    setMenu(null);
    setSwitcher(false);
    setView(v);
  };
  const back = () => go(current.name === "repos" && current.from === "details" ? { name: "details", id: current.id } : { name: "list" });
  /** Opens the repo picker of sandbox `id`, from the screen it shows on. */
  const chooseRepo = (id: string) => go({ name: "repos", id, from: current.name === "details" ? "details" : "list" });
  /** A repo picked: back to where the picker came from, where the step shows the clone. */
  const pickRepo = (id: string, repo: string) => {
    back();
    void run(() => openRepo(id, repo));
  };
  /** Sets the ADE up on the sandbox, then opens it. The ADE asks to confirm in its own window.
   * When opening it does not finish the job (Orca, Paseo, Rex, Paradev's first set-up), the back
   * end puts what to do next on the sandbox (state.nextSteps). */
  const connect = (id: string, ade: AdeId) => {
    void run(() => connectSandbox(id, ade));
  };
  /** Opens the sandbox in the ADE. */
  const open = (id: string, ade: AdeId) => {
    void run(() => openInAde(id, ade));
  };
  const remove = (s: SandboxView) => {
    void run(() => deleteSandbox(s.id)).then((ok) => {
      if (ok && s.connected) setNotice(t3Leftover(s.name));
    });
  };
  const create = (args: CreateArgs, size: string) => {
    made.current = null;
    onPending({ name: args.name, size });
    go({ name: "list" });
    void run(() => createSandbox(accountId, args));
  };
  const toggleMenu = (id: string, anchor: HTMLElement) =>
    setMenu((m) => (m && m.id === id && m.anchor === anchor ? null : { id, anchor }));
  const pickMode = (m: Mode) => {
    // The errors of the ADE the user leaves say nothing of the one they pick: the back end
    // drops them. Errors about the account, the sandbox or the connection stay.
    if (m !== mode) adeSwitched(accountId).catch(() => {});
    choose(m);
    setMenu(null);
    setFailure(null);
    setNotice(null);
  };

  // Retry belongs to the progress error only: another setup error (a reinstall, say) gets none.
  const retryId = p?.machineId;
  const retryAde = p?.ade ?? (mode === "instabox" ? null : mode);
  const onRetry = retryId && retryAde && sameError(pe, error) ? () => connect(retryId, retryAde) : undefined;
  const showError = !!error && error.kind !== "signedOut" && !progressOwnsError;
  const showNotice = !!notice && !needSetup;

  const isList = !needSetup && !picking && current.name === "list";
  // Sign-in has no header: it draws its own brand block. The list's header scrolls with it.
  let header = null;
  if (isList) {
    header = (
      <MainHeader
        state={state}
        mode={mode}
        switcherOpen={switcher}
        onSwitcherOpenChange={openSwitcher}
        onChoose={pickMode}
        tip={tip.shown}
        onTipDone={tip.dismiss}
        showHero={showHero}
      />
    );
  } else if (!needSetup && !picking) {
    const title =
      current.name === "new"
        ? "New sandbox"
        : current.name === "settings"
          ? "Settings"
          : current.name === "orbs"
            ? "Amp orbs"
          : current.name === "repos"
            ? `Choose a repo for ${sandbox?.name ?? ""}`
            : (sandbox?.name ?? "");
    header = (
      // The bar drags the window, except on its Back button.
      <header className="top sub" data-tauri-drag-region="deep">
        <button className="icon-btn hd" aria-label="Back to sandboxes" onClick={back}>
          <Back />
        </button>
        <span className="top-title">{title}</span>
      </header>
    );
  }

  const banners = (showError || showNotice || state.oldApp) && (
    <div className="banners">
      {showError && <ErrorNotice error={error!} state={state} mode={mode} onConnect={connect} onRetry={onRetry} />}
      {showNotice && (
        <div className="banner info" role="status">
          <span className="banner-text">{notice}</span>
        </div>
      )}
      {state.oldApp && <OldAppNotice run={run} />}
    </div>
  );

  let body;
  if (needSetup) {
    body = <Setup state={state} run={run} />;
  } else if (picking) {
    body = <AdePicker state={state} banners={banners} onContinue={pickMode} />;
  } else if (current.name === "new") {
    body = <NewSandbox state={state} run={run} mode={mode} onConnect={connect} onCreate={create} onBack={back} />;
  } else if (current.name === "settings") {
    body = <Settings state={state} run={run} onOrbs={() => go({ name: "orbs" })} />;
  } else if (current.name === "orbs") {
    body = <AmpOrbs state={state} run={run} />;
  } else if (current.name === "repos" && sandbox) {
    body = <RepoPicker key={sandbox.id} state={state} id={sandbox.id} onPick={(repo) => pickRepo(sandbox.id, repo)} />;
  } else if (sandbox?.role) {
    body = <OrbSandboxDetails key={sandbox.id} sandbox={sandbox} run={run} onOrbs={() => go({ name: "orbs" })} />;
  } else if (sandbox) {
    body = (
      <Details
        key={sandbox.id}
        state={state}
        sandbox={sandbox}
        run={run}
        mode={mode}
        agents={agents}
        onAgentStatus={onAgentStatus}
        onOpen={open}
        onConnect={connect}
        onChooseRepo={chooseRepo}
        onDelete={remove}
      />
    );
  } else {
    body = (
      <SandboxList
        header={<>{header}{banners}</>}
        showHero={showHero}
        state={state}
        run={run}
        mode={mode}
        agents={agents}
        pending={pending}
        menuFor={menu?.id ?? null}
        onNew={() => go({ name: "new" })}
        onSettings={() => go({ name: "settings" })}
        onOrbs={() => go({ name: "orbs" })}
        onOpen={open}
        onConnect={connect}
        onDetails={(id) => go({ name: "details", id })}
        onChooseRepo={chooseRepo}
        onMenu={toggleMenu}
        onAgentStatus={onAgentStatus}
      />
    );
  }

  const menuSandbox = menu && !needSetup && (current.name === "list" || current.name === "details") ? state.sandboxes.find((s) => s.id === menu.id) : undefined;
  const ambient = !needSetup && !showHero;
  // The picker keeps the plain look until the pick is saved.
  const shownMode = needSetup || picking ? "instabox" : mode;
  return (
    <main
      className={`popover${needSetup ? " sign-in-view" : isList || picking ? " main-view" : ""}${ambient ? " ambient-view" : ""}`}
      ref={root}
      data-mode={shownMode}
      onClickCapture={onClickCapture}
    >
      {ambient && <AppBackground mode={shownMode} />}
      {!isList && header}
      {!isList && !picking && banners}
      {body}
      {menu && menuSandbox && root.current && (
        <SandboxMenu
          key={menu.id}
          s={menuSandbox}
          state={state}
          run={run}
          mode={mode}
          anchor={menu.anchor}
          container={root.current}
          onOpen={open}
          onConnect={connect}
          onCopied={() => setNotice(SSH_COPIED)}
          onDelete={remove}
          onOrbs={() => go({ name: "orbs" })}
          onClose={closeMenu}
        />
      )}
      {/* Not keyed by the bare id: Details, a sibling, is, and React duplicates siblings with one key. */}
      {state.t3Switch && !needSetup && <T3SwitchGuide key={`t3-switch-${state.t3Switch.id}`} guide={state.t3Switch} run={run} />}
    </main>
  );
}
