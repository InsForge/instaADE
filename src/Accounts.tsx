import { useEffect, useRef, useState } from "react";
import { addAccount, cancelAddAccount, signOut, switchAccount } from "./api";
import { copyText, focusLost } from "./common";
import type { Run } from "./common";
import { Plus } from "./icons";
import SelectMenu from "./SelectMenu";
import type { AccountView, AppState } from "./types";
import unfold from "./assets/main-view/unfold.svg";

type Accounts = Pick<AppState, "accounts" | "accountId">;

/** The login, or what stands for it until the server named the user. `only`: no other account is
 * here, so nothing must tell them apart. */
const nameOf = (a: AccountView, only = false) => a.login ?? (only && a.status === "signedIn" ? "Signed in" : "Unknown account");
/** None while a new account signs in. */
const shownIn = (s: Accounts) => s.accounts.find((a) => a.id === s.accountId);
/** Whom the keychain signs in there, after "to". */
const signThemIn = (s: Accounts) => {
  const login = shownIn(s)?.login;
  return login ? `sign in ${login}` : "sign you in";
};
const ADD = "add";

/** What the list says of an account beside its name; null: nothing to say. */
function statusOf(a: AccountView, shown: boolean): string | null {
  if (a.status === "signedOut") return "Signed out";
  if (a.status === "starting") return "Starting";
  if (a.status === "unread") return "Needs the keychain";
  // An error or a next step in the account on the screen shows by itself.
  return a.attention && !shown ? "Needs you" : null;
}

function Avatar({ name, small = false }: { name: string; small?: boolean }) {
  return (
    <span className={`account-avatar${small ? " small" : ""}`} aria-hidden="true">
      {name.trim().charAt(0).toUpperCase()}
    </span>
  );
}

/** The account on the screen, in the list's footer: switches to another, or adds one. `name` is
 * the workspace, beside its circle, when no workspace picker stands there. */
export function AccountSwitcher({ state, run, name }: { state: Accounts; run: Run; name?: string }) {
  const only = state.accounts.length === 1;
  const own = shownIn(state);
  // One that is signed out waits for its sign-in, or for its removal.
  const waiting = state.accounts.some((a) => (a.attention || a.status === "signedOut") && a.id !== state.accountId);
  // An own workspace may have the name of its user.
  const label = [`Account${own?.login ? ` ${own.login}` : ""}`, name !== own?.login && name, waiting && "another account needs you"];
  return (
    <SelectMenu
      className="account-picker"
      label={label.filter(Boolean).join(", ")}
      value={state.accountId}
      above
      onChange={(id) => {
        void run(() => (id === ADD ? addAccount() : switchAccount(id)));
      }}
      options={[
        ...state.accounts.map((a) => {
          const status = statusOf(a, a.id === state.accountId);
          const login = nameOf(a, only);
          return {
            value: a.id,
            label: status ? `${login}, ${status.toLowerCase()}` : login,
            content: (
              <>
                <Avatar name={login} small />
                <span className="selection-label" title={login}>
                  {login}
                  {status && <span className="account-status">{status}</span>}
                </span>
              </>
            ),
          };
        }),
        {
          value: ADD,
          label: "Add account",
          content: (
            <>
              <span className="account-avatar small plain" aria-hidden="true">
                <Plus />
              </span>
              <span className="selection-label">Add account</span>
            </>
          ),
        },
      ]}
    >
      <span className="account-mark">
        <Avatar name={own ? nameOf(own, only) : "?"} small />
        {waiting && <span className="badge" aria-hidden="true" />}
      </span>
      {name && <span className="workspace-name" title={name}>{name}</span>}
      <img src={unfold} alt="" />
    </SelectMenu>
  );
}

/** The account whose sign-out waits for its second click. None once the popover lost the focus,
 * so no button stays armed while it is hidden. */
function useAsked() {
  const [asked, setAsked] = useState<string | null>(null);
  useEffect(() => {
    const forget = () => setAsked(null);
    window.addEventListener("blur", forget);
    return () => window.removeEventListener("blur", forget);
  }, []);
  return [asked, setAsked] as const;
}

/** Settings > Accounts: every account of this computer. All of them run at the same time. */
export function AccountsSection({ state, run }: { state: Accounts; run: Run }) {
  const several = state.accounts.length > 1;
  // With others in the list, the first click only asks. When an account goes, the next row moves
  // under the pointer, so the second click of a double click must not count.
  const [asked, setAsked] = useAsked();
  // The button that signed an account out goes with its row: the keyboard goes on from here.
  const add = useRef<HTMLButtonElement>(null);
  const count = useRef(state.accounts.length);
  useEffect(() => {
    if (state.accounts.length < count.current && focusLost()) add.current?.focus();
    count.current = state.accounts.length;
  }, [state.accounts.length]);
  return (
    <section className="section">
      <div className="section-head">
        <h2 className="section-label">{several ? "Accounts" : "Account"}</h2>
        <button ref={add} className="btn" onClick={() => run(() => addAccount())}>
          Add account
        </button>
      </div>
      <ul className="group" aria-label="Accounts">
        {state.accounts.map((a) => {
          const name = nameOf(a, !several);
          const shown = a.id === state.accountId;
          const status = statusOf(a, shown) ?? (several && shown ? "On screen now" : null);
          const out = a.status === "signedOut";
          const sure = several && asked === a.id;
          const end = out ? (sure ? "Confirm remove" : "Remove") : sure ? "Confirm sign out" : "Sign out";
          return (
            <li key={a.id} className="group-row account-profile">
              <Avatar name={name} />
              <div className="account-identity">
                <span className="account-name" title={name}>
                  {name}
                </span>
                {status && <span className="small muted">{status}</span>}
              </div>
              <div className="row-buttons">
                {/* Its room goes to the name while the longer button asks. */}
                {!shown && !sure && (
                  <button
                    className="btn"
                    aria-label={out ? `Sign in again as ${name}` : `Switch to ${name}`}
                    onClick={() => run(() => switchAccount(a.id))}
                  >
                    {out ? "Sign in" : "Switch"}
                  </button>
                )}
                <button
                  className="btn"
                  aria-label={several ? `${end} ${name}` : undefined}
                  onClick={(e) => {
                    if (e.detail > 1) return;
                    // Also after a sign-out that failed, the next click asks again.
                    setAsked(several && !sure ? a.id : null);
                    if (!several || sure) void run(() => signOut(a.id));
                  }}
                >
                  {end}
                </button>
              </div>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/** What the sign-in is for, when it is not the first one on this computer. */
export function signInPurpose(state: Accounts & Pick<AppState, "keychainRefused">): string | null {
  const own = shownIn(state);
  if (state.keychainRefused) return `InstaADE needs the keychain to ${signThemIn(state)}. Unlock it or allow InstaADE, then try again.`;
  if (own) return own.login ? `You are signed out of ${own.login}.` : null;
  if (!state.accounts.length) return null;
  const signedIn = state.accounts.every((a) => a.status === "signedIn");
  if (state.accounts.length === 1) return `Add another account. The other one stays ${signedIn ? "signed in" : "as it is"}.`;
  return `Add another account. The others stay ${signedIn ? "signed in" : "as they are"}.`;
}

function Switches({ accounts, run }: { accounts: AccountView[]; run: Run }) {
  return accounts.map((a) => (
    <button key={a.id} className="btn" title={nameOf(a)} onClick={() => run(() => switchAccount(a.id))}>
      <span className="selection-label">Switch to {nameOf(a)}</span>
    </button>
  ));
}

/** While the saved sign-in of the account on the screen is not read yet: why, and the way to
 * those whose keychain dialog was answered. It shows after a second (styles.css), so a start does
 * not flash it. */
export function StartingExits({ state, run }: { state: Accounts; run: Run }) {
  const others = state.accounts.filter((a) => a.id !== state.accountId && a.status !== "starting");
  return (
    <div className="setup starting" data-tauri-drag-region>
      <div className="sign-in">
        <p className="sign-in-code" role="status">
          InstaADE waits for the keychain to {signThemIn(state)}.
        </p>
        <Switches accounts={others} run={run} />
      </div>
    </div>
  );
}

/** Under the sign-in buttons: the way back to the accounts already here, and the removal of one
 * whose session ended. */
export function SignInExits({ state, run }: { state: Accounts; run: Run }) {
  const own = shownIn(state);
  const others = state.accounts.filter((a) => a.id !== state.accountId);
  const [asked, setAsked] = useAsked();
  // With others here, a removal takes two clicks, as in Settings.
  const sure = others.length > 0 && asked === own?.id;
  if (!own) {
    return others.length > 0 && (
      <button className="btn" onClick={() => run(() => cancelAddAccount())}>
        Cancel
      </button>
    );
  }
  return (
    <>
      <Switches accounts={others} run={run} />
      {own.status === "signedOut" && (
        <button
          className="btn"
          title={nameOf(own)}
          onClick={(e) => {
            if (e.detail > 1) return;
            setAsked(others.length > 0 && !sure ? own.id : null);
            if (!others.length || sure) void run(() => signOut(own.id));
          }}
        >
          <span className="selection-label">{sure ? "Confirm remove" : "Remove"} {nameOf(own)}</span>
        </button>
      )}
    </>
  );
}

/** The page the sign-in opened, to open it where the browser is not signed in as somebody else. */
export function SignInLink({ url, run }: { url: string; run: Run }) {
  const [copied, setCopied] = useState<string | null>(null);
  return (
    <div className="sign-in-link">
      <p className="sign-in-code">Is your browser signed in to another account? Open the link in a private window.</p>
      <button
        className="btn sm"
        onClick={() => {
          void run(() => copyText(Promise.resolve(url))).then((ok) => ok && setCopied(url));
        }}
      >
        {copied === url ? "Link copied" : "Copy sign-in link"}
      </button>
    </div>
  );
}
