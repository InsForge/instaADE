//! Keeps the side effects of a long flow (saving a credential, writing a config file or the
//! connected list, opening a link or a terminal, starting a process) from happening after the
//! account they began under has signed out or changed.
//!
//! One lock, the account lock (`Core::side_effects`), orders all of it. Every account change
//! (sign-out, a device sign-in, the session saved by the last run, a session the server
//! ended) takes it, moves the account count on, ends the old session and clears or saves the
//! stores before it lets go. A gate takes the same lock, compares the flow's account count
//! with the current one and does the work before it lets go, so a change can never fall
//! between the check and the work.
//!
//! A session the server ends (a refresh answers 401, in any command or background refresh)
//! tells a watcher the app starts for each session it installs. The watcher makes the same
//! change as a sign-out at once, so no command has to notice the end itself.
//!
//! Lock order, outermost first. A thread that holds one of these locks may take a later one,
//! never an earlier one, unless it only tries (`try_lock`) and does not wait:
//!
//! 1. the locks of `Accounts`: `main`, held until the account in `main` is read (`read_main`), or
//!    `mcp`, held through one `add_mcp`; then `changes`, held through a whole change of the list;
//!    then `inner`, held to find a core, to pick the one that shows, to save `accounts.json` and
//!    to read the cores' states;
//! 2. a connected-list store's own lock (the store writes through a gate);
//! 3. the account lock (`Core::side_effects`);
//! 4. the app state lock (`Core::inner`), held only for short reads and writes;
//! 5. a session's own lock (`auth`), which makes "check that the session is alive, then save
//!    or clear its tokens" one step;
//! 6. the stores themselves (keychain entries, files, in-memory test stores) and a session's
//!    end signal, which only wakes the watcher task and never runs it in place.
//!
//! Each instabox account of this computer has a `Core` of its own, so 3, 4 and 5 are one lock
//! per account, and a thread holds those of one account only. An account change is a change of
//! who is signed in to one core. Showing another account is none: it closes no gate but that of
//! the sign-in of a new account, which ends then. Lock 2 and
//! the lock of the SSH hosts file (`ssh_config`, one of 6) are shared by all accounts.
//!
//! A refresh holds its session's token lock across the network call and then takes 5; nothing
//! that holds 3, 4 or 5 waits for that token lock. `Accounts::inner`, 3 and 4 are never held
//! across an await, and the state is emitted only after all three are released.
//! `Accounts::changes` is held while a change waits for the keychain, but never while it waits
//! for the server. `Accounts::main` and `Accounts::mcp` are held while they wait for either.
//! Nothing that takes one of these three runs under a lock of 2 to 6. The only callbacks run
//! under 3 are the launches themselves (the URL opener, Terminal, the port forward, the
//! `claude` command); none of them calls back into the app.

/// A flow's permission to act. `run` does the work only while the flow's account is still
/// the current one, and it does the check and the work as one step with respect to every
/// account change.
pub trait Gate: Send + Sync {
    /// Runs `f` if the account is unchanged. Returns false when `f` did not run.
    fn run(&self, f: &mut dyn FnMut()) -> bool;
}

/// A gate that never closes, for flows that have no account.
pub struct Open;

impl Gate for Open {
    fn run(&self, f: &mut dyn FnMut()) -> bool {
        f();
        true
    }
}

/// Runs `f` through `gate`; None when the account changed and `f` did not run.
pub fn guarded<R>(gate: &dyn Gate, f: impl FnOnce() -> R) -> Option<R> {
    let mut f = Some(f);
    let mut out = None;
    gate.run(&mut || {
        if let Some(f) = f.take() {
            out = Some(f());
        }
    });
    out
}
