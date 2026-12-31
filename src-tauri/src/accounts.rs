//! The instabox accounts of this computer.
//!
//! Each account is a whole `Core`: its session, its data, its flows and its timers. Every one of
//! them runs all the time, so an install goes on, the SSH hosts keep working and the T3 proxies
//! wake their sandboxes in an account the popover does not show. `Accounts` holds the cores,
//! says which one shows, and sends the UI and the tray that one's state with the list of
//! accounts in it.
//!
//! An account has an id on this computer, which is not its user id. The first one is `main`, and
//! keeps the keychain entries InstaADE had when it knew one account only. Once it is signed out,
//! the next new account is `main` (`Inner::free_id`). The entries of any other end in its id
//! (`entry_name`). `accounts.json` lists the accounts and holds no secret.
//!
//! A change of the list (a switch, an account that comes or goes) is one step for every other
//! one (`Accounts::changes`), so two of them never meet halfway.
//!
//! Lock order: the locks here come before a core's locks (`gate`). Nothing here holds `inner`
//! while a core changes its account or sends a state. A core sends its state with no lock held.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use url::Url;

use crate::api::{self, Client, Credentials, Me};
use crate::app::{AppState, Core, Emitter, StepsShown, account_changed};
use crate::auth::{self, Session, TokenStore};
use crate::errors::ErrorView;
use crate::mcp::McpClient;
use crate::ssh_config;
use crate::t3proxy::hub::{AccountSource, ProxyAccount};

/// The id of the account whose secrets are in the entries of the releases with one account.
pub const MAIN: &str = "main";

/// How often the Amp orbs provider of an account the popover does not show is read.
const ORBS_CHECK: Duration = Duration::from_secs(12 * 3600);

/// The waits before the server is asked again whose sign-in was just approved.
const ASK_AGAIN: [Duration; 4] = if cfg!(test) {
    [Duration::from_millis(5); 4]
} else {
    [
        Duration::from_secs(1),
        Duration::from_secs(2),
        Duration::from_secs(4),
        Duration::from_secs(8),
    ]
};

type Res<T> = Result<T, ErrorView>;

/// The keychain entry `base` of account `id`.
pub fn entry_name(base: &str, id: &str) -> String {
    if id == MAIN {
        base.to_string()
    } else {
        format!("{base}-{id}")
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

fn valid_id(id: &str) -> bool {
    id == MAIN || (id.len() == 12 && id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')))
}

/// An account in the list the UI and the tray show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: String,
    /// None until the server or an earlier run named the user.
    pub login: Option<String>,
    pub status: AccountStatus,
    /// Something waits for the user there (`app::Glance::attention`).
    pub attention: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountStatus {
    SignedIn,
    /// Its session ended. It stays in the list until the user signs in again or removes it.
    SignedOut,
    /// Its saved sign-in is not read yet.
    Starting,
    /// The keychain did not give its saved sign-in, which is still there (`Accounts::read_again`).
    Unread,
}

// ---- accounts.json ---------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    shown: Option<String>,
    accounts: Vec<SavedAccount>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ended: Vec<Ended>,
}

/// A user whose account here ended, while their SSH hosts wait for `Accounts::settle_hosts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ended {
    user_id: i64,
    /// Their sandboxes (`app::HostsLeft`).
    sandboxes: Vec<String>,
    /// The hosts could not be removed. The next `settle_hosts` tries again, or the next launch,
    /// but not every state.
    #[serde(skip)]
    failed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedAccount {
    id: String,
    #[serde(default)]
    user_id: Option<i64>,
    #[serde(default)]
    login: Option<String>,
}

/// The list on disk; None: no file, as before the first account is saved. A file that cannot be
/// read is an error, never an empty list: the accounts in it have tokens in the keychain.
fn read_saved(path: &Path) -> Result<Option<Saved>, String> {
    let unreadable = |reason: String| {
        format!(
            "Could not read the list of accounts ({}): {reason}. It was left unchanged, so the other accounts do not show. Quit InstaADE, then repair the file. If you delete it, InstaADE forgets those accounts, but their sign-ins stay in the keychain.",
            path.display()
        )
    };
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unreadable(e.to_string())),
    };
    let saved: Saved = serde_json::from_slice(&bytes).map_err(|e| unreadable(e.to_string()))?;
    let mut seen = HashSet::new();
    if let Some(bad) = saved
        .accounts
        .iter()
        .find(|a| !valid_id(&a.id) || !seen.insert(a.id.as_str()))
    {
        return Err(unreadable(format!(
            "the account id {:?} is not one",
            bad.id
        )));
    }
    Ok(Some(saved))
}

fn write_saved(path: &Path, saved: &Saved) -> Result<(), String> {
    serde_json::to_vec_pretty(saved)
        .map_err(anyhow::Error::from)
        .and_then(|b| crate::t3proxy::store::write_private_synced(path, &b))
        .map_err(|e| format!("Could not save the list of accounts: {e:#}"))
}

// ---- Accounts --------------------------------------------------------------------------

/// What a new core gets of its place among the accounts.
pub struct Seat {
    pub id: String,
    /// Where the core sends its state.
    pub emit: Emitter,
    /// Whether the popover shows this account: only then may it show the popover or count it
    /// as shown.
    pub shown: Arc<dyn Fn() -> bool + Send + Sync>,
}

/// The sign-in store of the account with this id.
pub type TokenStores = Arc<dyn Fn(&str) -> Arc<dyn TokenStore> + Send + Sync>;

/// What the app gives `Accounts`. Tests put in-memory stores in place.
pub struct Parts {
    pub base: Url,
    /// `accounts.json`.
    pub file: PathBuf,
    /// A new core for the account in the seat, with its own stores.
    pub build: Arc<dyn Fn(Seat) -> Core + Send + Sync>,
    /// The sign-in store of an account.
    pub tokens: TokenStores,
    /// Sends a state to the UI and the tray.
    pub publish: Emitter,
    /// Whether the popover shows now.
    pub visible: Arc<dyn Fn() -> bool + Send + Sync>,
    /// `INSTABOX_API_KEY` is set, which signs in `main` at every launch.
    pub api_key: bool,
}

struct Slot {
    id: String,
    core: Arc<Core>,
    /// Who the account is, from the server or from an earlier run. None for one that never
    /// signed in, for one whose user the server did not name yet (`unnamed`), and for the only one
    /// after it signed out.
    user: Option<i64>,
    login: Option<String>,
    /// The server said in this run that it is `user`.
    named: bool,
    /// The keychain has a saved sign-in whose user the server did not name yet, or kept a secret
    /// of an account that signed out. It stays in the list, or that secret would have no entry.
    unnamed: bool,
    /// It is being ended: once it is signed out it is nobody's.
    leaving: bool,
    /// A second entry of a user whose saved sign-in the keychain did not give, so it could not be
    /// ended (`Accounts::tidy`), or kept something of it. The next launch tries again, and so does
    /// **Try again**.
    unended: bool,
    /// The keychain is about to get its sign-in (`Accounts::install`).
    arriving: bool,
    timer: Option<JoinHandle<()>>,
}

impl Slot {
    fn new(id: &str, core: Arc<Core>) -> Slot {
        Slot {
            id: id.to_string(),
            core,
            user: None,
            login: None,
            named: false,
            unnamed: false,
            leaving: false,
            unended: false,
            arriving: false,
            timer: None,
        }
    }

    fn known(&self) -> bool {
        self.user.is_some() || (self.unnamed && self.core.glance().saved)
    }

    /// It is in the list, and the keychain did not give its sign-in: another one in its place would
    /// end that unseen. The first launch after an update has no list, so a sign-in takes `main`
    /// then, as it did in the older release.
    fn unread(&self) -> bool {
        self.known() && self.core.glance().unread
    }

    /// Nobody's yet: it shows a sign-in, and is not in the list.
    fn blank(&self) -> bool {
        (!self.known() || self.leaving) && !self.core.glance().signed_in
    }

    /// Whether the list may be wrong about who this is: an older release, which knows `main`
    /// only, may have signed in somebody else there, whom the server did not name yet.
    fn unsure(&self) -> bool {
        let g = self.core.glance();
        self.id == MAIN && !self.named && (g.signed_in || g.unread)
    }

    fn view(&self) -> AccountView {
        let g = self.core.glance();
        AccountView {
            id: self.id.clone(),
            login: self.login.clone(),
            status: if g.signed_in {
                AccountStatus::SignedIn
            } else if g.starting {
                AccountStatus::Starting
            } else if g.unread {
                AccountStatus::Unread
            } else {
                AccountStatus::SignedOut
            },
            attention: g.attention,
        }
    }
}

struct Inner {
    slots: Vec<Slot>,
    shown: String,
    /// The account that showed before a new one was added: Cancel goes back there.
    before: Option<String>,
    /// Kept in `accounts.json`, so the hosts still go when the app quits before it knows.
    ended: Vec<Ended>,
    /// The list has no `main`, and the keychain did not say whether an older release signed
    /// somebody in there (`Accounts::find_main`).
    main_unread: bool,
    seq: u64,
    /// The list in the last state sent, so a change in an account that does not show is sent
    /// only when the list says it.
    sent: Vec<AccountView>,
    /// The list as last written.
    saved: Option<Saved>,
    /// The list that could not be written, as the user was told. Every state tries it again.
    unsaved: Option<Saved>,
    /// Why `accounts.json` could not be read. It is not written then, and no account is added
    /// to the one that shows.
    unreadable: Option<String>,
}

impl Inner {
    fn slot(&self, id: &str) -> Option<&Slot> {
        self.slots.iter().find(|s| s.id == id)
    }

    fn slot_mut(&mut self, id: &str) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|s| s.id == id)
    }

    fn shown_core(&self) -> Arc<Core> {
        self.slot(&self.shown)
            .or(self.slots.first())
            .expect("there is always an account")
            .core
            .clone()
    }

    fn views(&self) -> Vec<AccountView> {
        self.slots
            .iter()
            .filter(|s| !s.blank())
            .map(Slot::view)
            .collect()
    }

    /// Takes from each core who its account is, once the server named the user, and who it was
    /// when it ended.
    fn learn(&mut self) {
        for s in &mut self.slots {
            if let Some((user, login)) = s.core.glance().user {
                s.user = Some(user);
                s.login = Some(login);
                s.named = true;
            }
            if let Some(left) = s.core.take_hosts_left()
                && let Some(user_id) = left.user.or(s.user)
            {
                self.ended.push(Ended {
                    user_id,
                    sandboxes: left.sandboxes,
                    failed: false,
                });
            }
        }
    }

    /// Whether to ask the keychain now who is in `main`: it did not say so at the launch, and no
    /// account is left whose **Try again** would.
    fn asks_main(&self) -> bool {
        self.main_unread && !self.slots.iter().any(|s| s.core.glance().unread)
    }

    /// Two entries of one user, the one to keep first. An older release makes them: it knows
    /// `main` only, and may have signed somebody in there who is in the list too. So does
    /// `INSTABOX_API_KEY`, which signs in `main` for as long as it is set, and gives way.
    /// None while one of the two is still being read, while it is not sure who `main` is, and
    /// while the one to keep is not signed in: that may be so because the keychain is locked.
    fn double(&self) -> Option<(String, String)> {
        let rank = |s: &Slot| {
            (
                !s.core.glance().signed_in,
                s.core.uses_api_key(),
                s.id != MAIN,
            )
        };
        self.slots.iter().enumerate().find_map(|(n, a)| {
            let b = self.slots[n + 1..]
                .iter()
                .find(|b| b.user.is_some() && b.user == a.user)?;
            let unknown = |s: &Slot| s.core.glance().starting || s.unsure();
            if unknown(a) || unknown(b) {
                return None;
            }
            let (keep, go) = if rank(b) < rank(a) { (b, a) } else { (a, b) };
            let stays = keep.core.glance().signed_in && !keep.core.uses_api_key();
            (stays && !go.unended).then(|| (keep.id.clone(), go.id.clone()))
        })
    }

    /// An entry of nobody: its saved sign-in ended before the server named the user, or there was
    /// none.
    fn stray(&self) -> Option<&Slot> {
        self.slots.iter().find(|s| s.unnamed && s.blank())
    }

    /// Whether the SSH hosts of `user`, whose account here ended, stay: another account here is
    /// the same user, as an older release can make it. None while that is not known yet, of one
    /// whose saved sign-in is not read, or whom the server did not name.
    fn keeps_hosts(&self, user: i64) -> Option<bool> {
        let mut unknown = self.main_unread;
        for s in &self.slots {
            let g = s.core.glance();
            let who = s.user.filter(|_| !s.unsure());
            let maybe = who.is_none_or(|u| u == user);
            if maybe && who.is_some() && g.signed_in {
                return Some(true);
            }
            unknown |= maybe && (g.signed_in || g.unread);
        }
        (!unknown).then_some(false)
    }

    /// The id of a new account: `main` when it is free, whose keychain entries every release
    /// reads, unless `INSTABOX_API_KEY` takes it at the next launch.
    fn free_id(&self, api_key: bool) -> String {
        if self.slot(MAIN).is_none() && !api_key && !self.main_unread {
            MAIN.to_string()
        } else {
            new_id()
        }
    }

    /// Whether a sign-in whose user the server does not name goes in the account here: it is the
    /// only one, so there is nobody else to take them for. Not while somebody may be in `main` too,
    /// nor while the sign-in of an account in the list is not read: it would be lost when this
    /// is somebody else.
    fn takes_unnamed(&self) -> bool {
        let [only] = &self.slots[..] else {
            return false;
        };
        !self.main_unread && !only.unread()
    }

    /// The shown account's state, numbered, with the list. Read under the lock, so a state with
    /// a higher number is never an older one.
    fn compose(&mut self) -> AppState {
        self.seq += 1;
        let shown = self.shown_core().state();
        AppState {
            seq: self.seq,
            account_id: self.shown.clone(),
            accounts: self.views(),
            // A list that cannot be read stays a problem until the user repairs it.
            error: shown
                .error
                .or_else(|| self.unreadable.clone().map(ErrorView::other)),
            ..shown
        }
    }

    /// The account that shows once `id` is gone: the one before it, else the first signed in.
    fn next_to(&self, id: &str) -> Option<String> {
        let others = || self.slots.iter().filter(|s| s.id != id);
        self.before
            .as_deref()
            .and_then(|b| others().find(|s| s.id == b))
            .or_else(|| others().find(|s| s.core.glance().signed_in))
            .or_else(|| others().next())
            .map(|s| s.id.clone())
    }

    fn take(&mut self, id: &str) -> Option<Slot> {
        let at = self.slots.iter().position(|s| s.id == id)?;
        if self.before.as_deref() == Some(id) {
            self.before = None;
        }
        let slot = self.slots.remove(at);
        if let Some(t) = &slot.timer {
            t.abort();
        }
        Some(slot)
    }

    /// `take`, of an account that is nobody's yet.
    fn take_blank(&mut self, id: &str) -> Option<Slot> {
        self.slot(id).filter(|s| s.blank())?;
        self.take(id)
    }
}

pub struct Accounts {
    parts: Parts,
    me: Weak<Accounts>,
    /// Held through a whole change of the list, before `inner`. Never held while the server is
    /// asked, so a switch does not wait for the network.
    changes: tokio::sync::Mutex<()>,
    /// One `add_mcp` at a time: the accounts share the clients' configs.
    mcp: tokio::sync::Mutex<()>,
    /// One `read_main` at a time, until `main` is read.
    main: tokio::sync::Mutex<()>,
    inner: Mutex<Inner>,
    /// `start` ran: a new account gets its timer at once.
    started: OnceLock<()>,
}

/// The access token of a sign-in that is no account yet, to ask the server whose it is.
pub(crate) struct JustApproved(pub(crate) String);

#[async_trait::async_trait]
impl Credentials for JustApproved {
    async fn bearer(&self) -> api::Result<String> {
        Ok(self.0.clone())
    }
    async fn refreshed(&self) -> api::Result<String> {
        Ok(self.0.clone())
    }
}

impl Accounts {
    /// The accounts `accounts.json` lists, or `main` alone. They start with `start`.
    pub fn new(parts: Parts) -> Arc<Accounts> {
        let (saved, unreadable) = match read_saved(&parts.file) {
            Ok(s) => (s, None),
            Err(e) => (None, Some(e)),
        };
        let mut listed = saved.clone().unwrap_or_default();
        let on_disk = !listed.accounts.is_empty();
        if listed.accounts.is_empty() {
            listed.accounts.push(SavedAccount {
                id: MAIN.into(),
                user_id: None,
                login: None,
            });
        }
        let shown = listed
            .shown
            .filter(|s| listed.accounts.iter().any(|a| &a.id == s))
            .unwrap_or_else(|| listed.accounts[0].id.clone());
        let accounts = Arc::new_cyclic(|me| Accounts {
            parts,
            me: me.clone(),
            changes: tokio::sync::Mutex::new(()),
            mcp: tokio::sync::Mutex::new(()),
            main: tokio::sync::Mutex::new(()),
            inner: Mutex::new(Inner {
                slots: Vec::new(),
                shown,
                before: None,
                ended: listed.ended,
                main_unread: false,
                seq: 0,
                sent: Vec::new(),
                saved,
                unsaved: None,
                unreadable,
            }),
            started: OnceLock::new(),
        });
        let slots = listed
            .accounts
            .into_iter()
            .map(|a| {
                let core = accounts.build(&a.id);
                Slot {
                    user: a.user_id,
                    login: a.login,
                    unnamed: on_disk && a.user_id.is_none(),
                    ..Slot::new(&a.id, core)
                }
            })
            .collect();
        accounts.lock().slots = slots;
        accounts
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn build(&self, id: &str) -> Arc<Core> {
        let seat = Seat {
            id: id.to_string(),
            emit: {
                let (me, id) = (self.me.clone(), id.to_string());
                Arc::new(move |_: &AppState| {
                    if let Some(a) = me.upgrade() {
                        a.send(Some(&id));
                    }
                })
            },
            shown: {
                let (me, id) = (self.me.clone(), id.to_string());
                Arc::new(move || me.upgrade().is_some_and(|a| a.lock().shown == id))
            },
        };
        let core = Arc::new((self.parts.build)(seat));
        core.set_token_store((self.parts.tokens)(id), id == MAIN);
        core.set_placer({
            let (me, id) = (self.me.clone(), id.to_string());
            Arc::new(move |session, since| {
                let (me, id) = (me.clone(), id.clone());
                Box::pin(async move {
                    let accounts = me.upgrade().ok_or_else(account_changed)?;
                    accounts.place(&id, session, since).await
                })
            })
        });
        core
    }

    // ---- what the app asks ----

    /// The account the popover shows.
    pub fn shown(&self) -> Arc<Core> {
        self.lock().shown_core()
    }

    /// Account `id`, for a command from its screen that names no sandbox. The popover may show
    /// another account by now, and the command is not for that one.
    pub fn named(&self, id: &str) -> Res<Arc<Core>> {
        let g = self.lock();
        g.slot(id)
            .map(|s| s.core.clone())
            .ok_or_else(account_changed)
    }

    /// Every account's core.
    pub fn cores(&self) -> Vec<Arc<Core>> {
        self.lock().slots.iter().map(|s| s.core.clone()).collect()
    }

    /// Runs `f` on every account, for what is the same in all: a fact about this computer.
    pub fn each(&self, f: impl Fn(&Core)) {
        for core in self.cores() {
            f(&core);
        }
    }

    /// The account whose sandbox `id` is: the shown one when it has it, else another that does.
    /// So an action the user picked just before a switch still runs in its own account. One of an
    /// account that is gone, such as from a tray menu that was open, runs in none. With one
    /// account here it runs in that one, and the server says that the sandbox is not there.
    pub fn of_sandbox(&self, id: &str) -> Res<Arc<Core>> {
        let shown = self.shown();
        if shown.has_sandbox(id) {
            return Ok(shown);
        }
        let cores = self.cores();
        match cores.iter().find(|c| c.has_sandbox(id)) {
            Some(core) => Ok(core.clone()),
            None if cores.len() == 1 => Ok(shown),
            None => Err(account_changed()),
        }
    }

    /// The accounts for the T3 proxies, which serve the sandboxes of all of them.
    pub fn for_proxies(&self) -> AccountSource {
        let me = self.me.clone();
        Arc::new(move || {
            let Some(accounts) = me.upgrade() else {
                return Vec::new();
            };
            let mut g = accounts.lock();
            g.learn();
            // One whose saved sign-in is not read yet may have any sandbox, also when no list has it.
            // So may those of a list that could not be read.
            let unknown = g.main_unread || g.unreadable.is_some();
            let unread = unknown.then_some(ProxyAccount {
                user: None,
                login: None,
                client: None,
                unread: g.main_unread,
            });
            g.slots
                .iter()
                .filter(|s| !s.blank() || s.core.glance().starting)
                .map(|s| ProxyAccount {
                    user: s.user.filter(|_| !s.unsure()),
                    login: s.login.clone(),
                    client: s.core.current_client(),
                    unread: s.core.glance().unread,
                })
                .chain(unread)
                .collect()
        })
    }

    /// The state for the UI, now.
    pub fn state(&self) -> AppState {
        let mut g = self.lock();
        g.learn();
        g.compose()
    }

    /// Reads the saved sign-ins and refreshes every account from here on. Returns once each was
    /// read and refreshed once.
    pub async fn start(&self) {
        let _ = self.started.set(());
        let ids: Vec<String> = self.lock().slots.iter().map(|s| s.id.clone()).collect();
        for id in &ids {
            self.run_timer(id);
        }
        // `start_one` makes the first check of each account.
        let me = self.me.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(ORBS_CHECK).await;
                let Some(accounts) = me.upgrade() else { return };
                accounts.check_hidden_orbs().await;
            }
        });
        // The accounts in the list do not wait while the user is asked about `main`.
        let main = async {
            let found = self.find_main(&self.main.lock().await, false).await;
            if let Some(main) = found {
                self.run_timer(MAIN);
                self.read(vec![main]).await;
            }
        };
        tokio::join!(self.read(self.cores()), main);
    }

    /// Asks the keychain again for every sign-in it did not give, once it is unlocked.
    pub async fn read_again(&self) {
        let mut cores = self.cores();
        cores.retain(|c| c.read_again());
        // A second entry it did not let go may end now (`tidy`).
        (self.lock().slots.iter_mut()).for_each(|s| s.unended = false);
        self.read(cores).await;
    }

    /// `Core::start`. The Amp orbs provider of an account that is hidden is read next, and nobody
    /// waits for that, nor does it wait for the other accounts.
    async fn start_one(me: Weak<Accounts>, core: Arc<Core>) {
        core.start().await;
        tokio::spawn(async move {
            if let Some(accounts) = me.upgrade() {
                accounts.check_orbs_if_hidden(&core).await;
            }
        });
    }

    /// Reads the saved sign-ins of `cores`.
    async fn read(&self, cores: Vec<Arc<Core>>) {
        let start = |c: &Arc<Core>| tokio::spawn(Self::start_one(self.me.clone(), c.clone()));
        for s in cores.iter().map(start).collect::<Vec<_>>() {
            let _ = s.await;
        }
        if cores.iter().any(|c| c.glance().signed_in) {
            self.shown().start_t3_proxies().await;
        }
        self.read_main().await;
    }

    /// Asks the keychain again who is in `main`, once every other account is read, signed in or
    /// gone (`Inner::asks_main`): the user may have closed only the first of its dialogs.
    async fn read_main(&self) {
        let one = self.main.lock().await;
        if !self.lock().asks_main() {
            return;
        }
        let Some(main) = self.find_main(&one, true).await else {
            return;
        };
        self.run_timer(MAIN);
        if !main.state().keychain_refused {
            Self::start_one(self.me.clone(), main.clone()).await;
        }
        if main.glance().signed_in {
            main.start_t3_proxies().await;
        }
    }

    /// An older release knows `main` only. It signs in there also when the list has no `main`
    /// any more, and that account belongs in the list. Returns the account when this call added
    /// it, signed in with what the keychain gave. With `list`, it also adds an account whose sign-in the keychain refuses, because no
    /// other account offers **Try again** then.
    ///
    /// The keychain may ask the user, who did not ask for this, so a change of the list does not
    /// wait for the answer. Until it comes, `main_unread` keeps `main` free.
    /// `_one` is the lock `main`.
    async fn find_main(
        &self,
        _one: &tokio::sync::MutexGuard<'_, ()>,
        list: bool,
    ) -> Option<Arc<Core>> {
        {
            let mut g = self.lock();
            if g.unreadable.is_some() || g.slot(MAIN).is_some() {
                return None;
            }
            g.main_unread = true;
        }
        let (base, store) = (self.parts.base.clone(), (self.parts.tokens)(MAIN));
        let found = tokio::task::spawn_blocking(move || Session::load(&base, store, true));
        let found = found.await.unwrap_or(Ok(None));
        let refused = found.is_err();
        let _one = self.changes.lock().await;
        if !matches!(found, Ok(Some(_))) && !(refused && list) {
            self.lock().main_unread = refused;
            if list {
                // Nobody is there, so the SSH hosts that waited for the answer can go.
                self.send(None);
            }
            return None;
        }
        let core = self.build(MAIN);
        core.take_computer_facts(&self.shown().state());
        if let Ok(Some(session)) = found {
            core.install_session(session, core.account());
        } else {
            core.keychain_refused(core.account());
            core.begin_blank();
        }
        {
            // In one step: a T3 pairing may be of this account (`for_proxies`).
            let mut g = self.lock();
            g.main_unread = false;
            g.slots.push(Slot {
                unnamed: true,
                ..Slot::new(MAIN, core.clone())
            });
        }
        self.send(None);
        Some(core)
    }

    /// Reads the Amp orbs provider of every account the popover does not show, in the workspace
    /// that account is in, which renews its instabox key in time. The UI reads the one of the
    /// account it shows. A provider that does not run is not asked, so nothing wakes.
    async fn check_hidden_orbs(&self) {
        for core in self.cores() {
            self.check_orbs_if_hidden(&core).await;
        }
    }

    async fn check_orbs_if_hidden(&self, core: &Arc<Core>) {
        if !Arc::ptr_eq(core, &self.shown()) && core.glance().signed_in {
            let _ = core.orbs_refresh().await;
        }
    }

    /// Looks for the ADEs on this computer now, for every account.
    pub async fn refresh_ades(&self) -> Res<()> {
        let found = self.shown().find_ades().await;
        for core in self.cores() {
            core.take_ades(found.clone());
        }
        Ok(())
    }

    /// Adds the instabox MCP server to `client` for account `id`. A client has one, with the key
    /// of the account that added it, so another account is told whose it is.
    pub async fn add_mcp(&self, id: &str, client: McpClient) -> Res<()> {
        let core = self.named(id)?;
        let since = core.account();
        let _one = self.mcp.lock().await;
        if let Err(e) = self.may_add_mcp(&core, client).await {
            return core.settle_in(since, Err(e));
        }
        core.add_mcp(client, since).await
    }

    /// An error when `client` has the server with the key that another account here keeps, or
    /// when the keychain does not say whose key it is.
    async fn may_add_mcp(&self, core: &Arc<Core>, client: McpClient) -> Res<()> {
        let used = core.mcp_key_in(client).await;
        if used.is_none() || core.mcp_key().await? == used {
            return Ok(());
        }
        for other in self.cores() {
            if !Arc::ptr_eq(&other, core) && other.mcp_key().await? == used {
                let login = other.glance().user.map(|(_, l)| l);
                return Err(ErrorView::other(format!(
                    "{} has the instabox MCP server already, with the key of {}. Remove it there first.",
                    client.name(),
                    login.as_deref().unwrap_or("another account")
                )));
            }
        }
        Ok(())
    }

    /// Refreshes account `id` on its timer. Only the account the open popover shows refreshes at
    /// the fast rate.
    fn run_timer(&self, id: &str) {
        if self.started.get().is_none() {
            return;
        }
        let Ok(core) = self.named(id) else {
            return;
        };
        let (visible, me, own) = (self.parts.visible.clone(), self.me.clone(), id.to_string());
        let timer =
            tokio::spawn(core.run_loop(move || {
                me.upgrade().is_some_and(|a| a.lock().shown == own) && visible()
            }));
        match self.lock().slot_mut(id) {
            Some(s) => s.timer = Some(timer),
            None => timer.abort(),
        }
    }

    // ---- sending the state ----

    /// Sends the shown account's state: anyway (None), or after a change of account `from` when
    /// the popover shows that one, or when the list says something else now.
    fn send(&self, from: Option<&str>) {
        let (state, problem, untidy) = {
            let mut g = self.lock();
            // A core that is not among the accounts yet, or no more. Nothing may be saved for
            // it: at launch the cores are built before the list has them.
            if from.is_some_and(|f| g.slot(f).is_none()) {
                return;
            }
            g.learn();
            let problem = self.save(&mut g);
            let send = from.is_none_or(|f| g.shown == f || g.views() != g.sent);
            let state = send.then(|| {
                let state = g.compose();
                g.sent.clone_from(&state.accounts);
                state
            });
            let settles = |e: &Ended| !e.failed && g.keeps_hosts(e.user_id).is_some();
            let untidy = g.double().is_some()
                || g.stray().is_some()
                || g.ended.iter().any(settles)
                // Not while `read_main` runs, which may wait for the user.
                || (g.asks_main() && self.main.try_lock().is_ok());
            (state, problem, untidy)
        };
        if let Some(s) = state {
            (self.parts.publish)(&s);
        }
        if let Some(e) = problem {
            let _ = self.shown().settle::<()>(Err(ErrorView::other(e)));
        }
        if untidy && let (Some(me), Ok(rt)) = (self.me.upgrade(), Handle::try_current()) {
            rt.spawn(async move {
                me.tidy().await;
                me.read_main().await;
            });
        }
    }

    /// Settles the SSH hosts of the accounts that ended, and ends every second entry of a user,
    /// which leaves its hosts to the entry that stays.
    async fn tidy(&self) {
        let _one = self.changes.lock().await;
        let _ = self.settle_hosts();
        loop {
            let stray = self.lock().stray().map(|s| (s.id.clone(), s.core.clone()));
            let Some((id, core)) = stray else { break };
            // The keychain may have kept a secret of it in an earlier run. While it does, the entry
            // stays, and is of nobody no more (`Slot::known`).
            let _ = core.merge_away();
            if core.glance().saved {
                continue;
            }
            let (shows, next) = {
                let g = self.lock();
                (g.shown == id, g.next_to(&id))
            };
            if let Some(next) = next {
                // One the user looks at goes too, as after **Try again** on an account of nobody.
                if shows {
                    let _ = self.show(&next);
                }
                self.lock().take(&id);
            } else if let Some(only) = self.lock().slot_mut(&id) {
                // It stays for the sign-in that shows.
                only.unnamed = false;
            }
        }
        loop {
            let Some((keep, go)) = self.lock().double() else {
                return;
            };
            // A sign-in the keychain does not give cannot be ended either, and nothing would know
            // it once its entry is gone.
            if (self.parts.tokens)(&go).load().is_err() {
                if let Some(s) = self.lock().slot_mut(&go) {
                    s.unended = true;
                }
                continue;
            }
            let shows = self.lock().shown == go;
            if shows && self.show(&keep).is_err() {
                return;
            }
            let Some(core) = self.lock().slot_mut(&go).map(|s| {
                s.leaving = true;
                s.core.clone()
            }) else {
                return;
            };
            // What `main` saved is not of the user the key signed in, so it stays. An entry stays in
            // the list while the keychain keeps something of it (`Slot::unended`).
            let kept = if core.uses_api_key() {
                core.end_flows();
                false
            } else {
                let _ = core.merge_away();
                core.glance().saved
            };
            {
                let mut g = self.lock();
                if !kept {
                    g.take(&go);
                } else if let Some(s) = g.slot_mut(&go) {
                    s.leaving = false;
                    s.unended = true;
                }
            }
            self.send(None);
        }
    }

    /// Takes away the SSH hosts of every user whose account here ended, unless another account
    /// is that user too (`keeps_hosts`). Called inside a change of the list, so nobody signs in
    /// meanwhile. Returns the first failure, which the account shows too.
    fn settle_hosts(&self) -> Res<()> {
        let due = {
            let mut g = self.lock();
            g.learn();
            let ended = std::mem::take(&mut g.ended);
            let mut due = Vec::new();
            for e in ended {
                match g.keeps_hosts(e.user_id) {
                    Some(true) => {}
                    None => g.ended.push(e),
                    Some(false) => {
                        let slot = g.slots.iter().find(|s| s.user == Some(e.user_id));
                        let core = slot.map_or_else(|| g.shown_core(), |s| s.core.clone());
                        due.push((e, core));
                    }
                }
            }
            due
        };
        let mut r = Ok(());
        for (ended, core) in due {
            let gone = ssh_config::remove_account(&core.home, ended.user_id, &ended.sandboxes);
            if let Err(e) = gone {
                self.lock().ended.push(Ended {
                    failed: true,
                    ..ended
                });
                r = r.and(core.settle(Err(ErrorView::other(format!("{e:#}")))));
            }
        }
        let problem = self.save(&mut self.lock());
        r.and(problem.map_or(Ok(()), |e| Err(ErrorView::other(e))))
    }

    /// Writes `accounts.json` when it does not say what the list says. Returns the failure, once
    /// for each list.
    fn save(&self, g: &mut Inner) -> Option<String> {
        if g.unreadable.is_some() {
            return None;
        }
        // One that is leaving stays until its saved sign-in is gone, and one that arrives is there
        // before it: a quit meanwhile would lose that.
        let here = |s: &&Slot| s.known() || s.core.glance().signed_in;
        let accounts: Vec<SavedAccount> = g
            .slots
            .iter()
            .filter(|s| here(s) || s.arriving)
            .map(|s| SavedAccount {
                id: s.id.clone(),
                user_id: s.user,
                login: s.login.clone(),
            })
            .collect();
        let listed = |id: &String| g.slots.iter().filter(here).any(|s| &s.id == id);
        // A new account that shows its sign-in is not in the list: the next launch shows the
        // one before it.
        let shown = Some(&g.shown)
            .filter(|s| listed(s))
            .or(g.before.as_ref().filter(|b| listed(b)))
            .cloned();
        let now = Saved {
            shown,
            accounts,
            ended: g.ended.clone(),
        };
        // Before the first account there is nothing to write.
        if g.saved.as_ref() == Some(&now) || (g.saved.is_none() && now.accounts.is_empty()) {
            g.unsaved = None;
            return None;
        }
        match write_saved(&self.parts.file, &now) {
            Ok(()) => {
                g.saved = Some(now);
                g.unsaved = None;
                None
            }
            Err(e) => {
                let told = g.unsaved.replace(now.clone()) == Some(now);
                (!told).then_some(e)
            }
        }
    }

    // ---- switch, add, remove ----

    /// Shows account `id`. The one that showed keeps running; a new one that never signed in
    /// goes, and its sign-in with it.
    pub async fn switch(&self, id: &str) -> Res<()> {
        let _one = self.changes.lock().await;
        self.show(id)
    }

    /// `switch`, inside a change of the list.
    fn show(&self, id: &str) -> Res<()> {
        let (old, new, dropped) = {
            let mut g = self.lock();
            if g.shown == id {
                return Ok(());
            }
            let Some(new) = g.slot(id).map(|s| s.core.clone()) else {
                return Err(ErrorView::other("This account is not on this computer"));
            };
            let old = g.shown_core();
            let was = std::mem::replace(&mut g.shown, id.to_string());
            g.before = None;
            let dropped = g.take_blank(&was);
            (old, new, dropped)
        };
        self.hand_over(&old, &new);
        if let Some(s) = dropped {
            s.core.end_sign_in();
        }
        self.send(None);
        Ok(())
    }

    /// The popover goes from account `old` to `new`: it starts on the list there, nothing that
    /// came before holds it open, and a sign-in there knows what is known of this computer.
    fn hand_over(&self, old: &Core, new: &Core) {
        old.release_popover();
        new.release_popover();
        new.set_picked(old.picked());
        new.set_screen(StepsShown::All);
        if !new.glance().signed_in {
            new.take_computer_facts(&old.state());
        }
    }

    /// Shows the sign-in of a new account. The others stay signed in.
    pub async fn add(&self) -> Res<()> {
        let _one = self.changes.lock().await;
        let id = {
            let g = self.lock();
            if let Some(e) = &g.unreadable {
                return Err(ErrorView::other(e.clone()));
            }
            if g.slot(&g.shown).is_some_and(Slot::blank) {
                return Ok(());
            }
            g.free_id(self.parts.api_key)
        };
        let new = self.build(&id);
        new.begin_blank();
        let old = {
            let mut g = self.lock();
            let old = g.shown_core();
            g.slots.push(Slot::new(&id, new.clone()));
            g.before = Some(std::mem::replace(&mut g.shown, id.clone()));
            old
        };
        self.hand_over(&old, &new);
        self.run_timer(&id);
        self.send(None);
        Ok(())
    }

    /// Cancel on the sign-in of a new account: back to the account that showed before.
    pub async fn cancel_add(&self) -> Res<()> {
        let _one = self.changes.lock().await;
        let back = {
            let g = self.lock();
            g.slot(&g.shown)
                .filter(|s| s.blank())
                .and_then(|s| g.next_to(&s.id))
        };
        match back {
            Some(id) => self.show(&id),
            None => Ok(()),
        }
    }

    /// Signs account `id` out and takes it off the list. Only what is that account's goes: its
    /// session, its tokens and its SSH hosts. When it was the last one, the sign-in shows.
    ///
    /// When the keychain keeps one of its secrets, as while it is locked, the account stays in the
    /// list, or nothing would know that secret. The user can remove it again.
    pub async fn sign_out(&self, id: &str) -> Res<()> {
        let _one = self.changes.lock().await;
        let (core, showed, next, user) = {
            let mut g = self.lock();
            g.learn();
            let Some((core, user)) = g.slot(id).map(|s| (s.core.clone(), s.user)) else {
                return Ok(());
            };
            let showed = g.shown == id;
            (core, showed, showed.then(|| g.next_to(id)).flatten(), user)
        };
        // Another account shows first, so the sign-in does not flash.
        if let Some(next) = next {
            let _ = self.show(&next);
        }
        if let Some(s) = self.lock().slot_mut(id) {
            s.leaving = true;
        }
        let r = core.sign_out().await;
        let kept = core.glance().saved;
        let r = r.and(self.settle_hosts());
        let mut removed = false;
        let elsewhere = {
            let mut g = self.lock();
            let several = g.slots.len() > 1;
            if several && !kept {
                g.take(id);
                removed = true;
            } else if let Some(s) = g.slot_mut(id) {
                s.leaving = false;
                s.unnamed = kept;
                if !kept {
                    s.user = None;
                    s.login = None;
                }
            }
            g.shown != id
        };
        // Its T3 pairings end too, unless another account here is that user or has the sandbox.
        let others = self.cores();
        let is_here = |u| self.lock().slots.iter().any(|s| s.user == Some(u));
        if let Some(user) = user.filter(|u| removed && !is_here(*u)) {
            let shared = |sandbox: &str| others.iter().any(|c| c.has_sandbox(sandbox));
            core.release_t3_pairings(user, shared).await;
        }
        self.send(None);
        // The user does not see the error line of that account. A success clears the line of the
        // screen they clicked on, and not that of the account that shows only now.
        if elsewhere && (r.is_err() || !showed) {
            return self.shown().settle(r);
        }
        r
    }

    // ---- a finished sign-in ----

    /// Puts the session of a sign-in that began on account `from`, under its account count
    /// `since`, in the account whose user signed in:
    ///
    /// - the account `from`, when it is new, or when it is that user's and its session ended;
    /// - another account here whose session ended, when it is that user's;
    /// - a new account, when `from` is somebody else's whose session ended, or is in the list and
    ///   the keychain did not say whose it is.
    ///
    /// Two accounts here must not be one user: they would share their sandboxes and SSH hosts, and
    /// a command could not tell them apart. So a user who is signed in here already is an error
    /// that says so. The browser causes that when it is still signed in as them. (`tidy` ends a
    /// second entry that came another way.)
    async fn place(&self, from: &str, session: Session, since: u64) -> Res<Arc<Core>> {
        let token = session.current_access_token().unwrap_or_default();
        let r = self.place_as(from, session, since, &token).await;
        if r.is_err() {
            // Nobody's session: it ends on the server too.
            let base = self.parts.base.clone();
            tokio::spawn(async move { auth::logout_with(&base, &token).await });
        }
        r
    }

    async fn place_as(
        &self,
        from: &str,
        session: Session,
        since: u64,
        token: &str,
    ) -> Res<Arc<Core>> {
        let gone = || {
            let g = self.lock();
            g.slot(from).is_none_or(|s| s.core.account() != since)
        };
        let me = match self.approved_by(token, gone).await {
            Ok(me) => me,
            Err(e) => return self.place_unnamed(from, session, since, e).await,
        };
        if let Err(e) = self.name_everyone(from).await {
            return Err(if gone() { account_changed() } else { e });
        }
        let _one = self.changes.lock().await;

        // None: a new account.
        let (to, asked) = {
            let mut g = self.lock();
            g.learn();
            let Some(at) = g.slot(from).filter(|s| s.core.account() == since) else {
                return Err(account_changed());
            };
            let asked = at.core.clone();
            // Somebody whose session ended there, whom the user meant to sign in again.
            let wanted = (at.login.clone()).filter(|_| at.user.is_some_and(|u| u != me.user_id));
            // One that may be somebody else, whom the keychain did not give, keeps its place.
            let is_me = |s: &&Slot| s.user == Some(me.user_id) && (s.id == from || !s.unsure());
            let signed_in = |s: &&Slot| is_me(s) && s.core.glance().signed_in;
            let mine = (g.slots.iter().find(signed_in)).or_else(|| g.slots.iter().find(is_me));
            let to = match mine {
                Some(s) if s.core.glance().signed_in => {
                    let aim = match wanted {
                        Some(login) => format!("To sign in {login}"),
                        None => "To add another account".into(),
                    };
                    return Err(ErrorView::other(format!(
                        "You are already signed in as {0} here, and so is your browser. {aim}, sign in again, click Copy sign-in link, and open the link in a private window.",
                        me.login
                    )));
                }
                Some(s) => Some((s.id.clone(), s.core.clone(), s.core.account())),
                None if at.user.is_none() && !at.unread() => {
                    Some((at.id.clone(), at.core.clone(), since))
                }
                // The list could not say who this is, so the next launch would not know them.
                None => match &g.unreadable {
                    Some(e) => return Err(ErrorView::other(e.clone())),
                    None => None,
                },
            };
            (to, asked)
        };
        let (id, core, count) = match to {
            Some(here) => here,
            None => {
                let id = self.lock().free_id(self.parts.api_key);
                let core = self.build(&id);
                core.begin_blank();
                self.lock().slots.push(Slot::new(&id, core.clone()));
                self.run_timer(&id);
                let count = core.account();
                (id, core, count)
            }
        };
        if id != from {
            core.take_computer_facts(&asked.state());
        }
        if let Err(e) = self.install(&id, &core, session, count) {
            if id != from {
                self.lock().take_blank(&id);
            }
            self.send(None);
            return Err(e);
        }
        let shows = {
            let mut g = self.lock();
            if let Some(s) = g.slot_mut(&id) {
                s.user = Some(me.user_id);
                s.login = Some(me.login.clone());
                s.named = true;
            }
            // The user may show another account by now; the sign-in does not take them away.
            let shows = g.shown == from && id != from;
            if shows {
                g.shown.clone_from(&id);
            }
            if g.shown == id {
                g.before = None;
            }
            if id != from {
                g.take_blank(from);
            }
            shows
        };
        if shows {
            self.hand_over(&asked, &core);
        }
        // Nobody waits for another sign-in that began on the same screen.
        if id != from {
            asked.end_sign_in();
        }
        self.send(None);
        Ok(core)
    }

    /// `Core::install_signed_in` in entry `id`, which `accounts.json` names first: nothing would
    /// know what the keychain has there if the app quits meanwhile. So a sign-in that the file
    /// cannot name is an error. Every launch looks in `main`, whatever the file says.
    fn install(&self, id: &str, core: &Arc<Core>, session: Session, since: u64) -> Res<()> {
        let arriving = |g: &mut Inner, on| {
            if let Some(s) = g.slot_mut(id) {
                s.arriving = on;
            }
        };
        {
            let mut g = self.lock();
            arriving(&mut g, true);
            // The user is told now, also when they were told before.
            g.unsaved = None;
            if let Some(e) = self.save(&mut g) {
                g.unsaved = None;
                let named = |s: &Saved| s.accounts.iter().any(|a| a.id == id);
                if id != MAIN && !g.saved.as_ref().is_some_and(named) {
                    arriving(&mut g, false);
                    return Err(ErrorView::other(e));
                }
                // Else the next state says what is wrong.
            }
        }
        let session = session.stored_in((self.parts.tokens)(id));
        let r = core.install_signed_in(session, since);
        arriving(&mut self.lock(), false);
        r.map(|_| ())
    }

    /// Whose sign-in `token` is. The user approved it in the browser already, so a server that
    /// does not answer or fails is asked again for a while, until the sign-in is `gone`.
    async fn approved_by(&self, token: &str, gone: impl Fn() -> bool) -> Res<Me> {
        let asked = Arc::new(JustApproved(token.to_string()));
        let client = Client::new(self.parts.base.clone(), asked);
        let mut waits = ASK_AGAIN.iter();
        loop {
            let e = match client.me().await {
                Ok(me) => return Ok(me),
                Err(e) => e,
            };
            let again = e.is_network() || e.status >= 500 || e.status == 429;
            match waits.next() {
                Some(wait) if again && !gone() => tokio::time::sleep(*wait).await,
                _ => return Err(e.into()),
            }
        }
    }

    /// Puts the session, whose user the server did not name for the reason `why`, in the only
    /// account here. The next refresh names the user, who may be another one than the user whose
    /// session ended here before. With several accounts, `why` is the error.
    async fn place_unnamed(
        &self,
        from: &str,
        session: Session,
        since: u64,
        why: ErrorView,
    ) -> Res<Arc<Core>> {
        let _one = self.changes.lock().await;
        let (core, was, ended) = {
            let mut g = self.lock();
            let takes = g.takes_unnamed();
            let slot = g.slot_mut(from).filter(|s| s.core.account() == since);
            let slot = slot.ok_or_else(account_changed)?;
            if !takes {
                return Err(why);
            }
            let unnamed = std::mem::replace(&mut slot.unnamed, true);
            let was = (slot.user.take(), slot.login.take(), unnamed);
            let core = slot.core.clone();
            // In the list with the new sign-in, so a quit does not leave the hosts either.
            let ended = g.ended.clone();
            g.ended.extend(was.0.map(|user_id| Ended {
                user_id,
                sandboxes: Vec::new(),
                failed: false,
            }));
            (core, was, ended)
        };
        let r = self.install(from, &core, session, since);
        if r.is_err() {
            let mut g = self.lock();
            g.ended = ended;
            if let Some(s) = g.slot_mut(from) {
                (s.user, s.login, s.unnamed) = was;
            }
        }
        self.send(None);
        r.map(|_| core)
    }

    /// Learns the user of every signed-in account but `from` whose user is not known or not sure,
    /// so a sign-in is never taken for the wrong person.
    async fn name_everyone(&self, from: &str) -> Res<()> {
        let unknown: Vec<_> = self
            .lock()
            .slots
            .iter()
            .filter(|s| s.id != from && (s.user.is_none() || s.unsure()))
            .filter(|s| {
                let g = s.core.glance();
                g.signed_in && g.user.is_none()
            })
            .map(|s| (s.core.clone(), s.login.clone()))
            .collect();
        for (core, login) in unknown {
            core.refresh_and_sync(true).await;
            let g = core.glance();
            if g.signed_in && g.user.is_none() {
                let of = login.unwrap_or("the Unknown account".into());
                return Err(ErrorView::other(format!(
                    "InstaADE could not read who is signed in as {of} here. Try again in a moment, or sign out there first."
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::api::{SshToken, Tokens};
    use crate::auth::{MemoryStore, Provider};
    use crate::connected::MemoryConnectedStore;
    use crate::errors::ErrorKind;
    use crate::mcp::{KeyStore, MemoryKeyStore};
    use crate::ssh::{Kind, MemorySshStore, SshTokenStore};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate, matchers::any};

    const ALEX: i64 = 7;
    const BO: i64 = 8;
    const CARA: i64 = 9;

    /// An instabox with several people: each has a sandbox, and sees only that one.
    #[derive(Default)]
    struct World {
        /// Who approves the next sign-in in the browser; None: nobody yet.
        browser: Option<i64>,
        /// The person of each access token that works.
        sessions: HashMap<String, i64>,
        logged_out: Vec<String>,
        given: u32,
        /// How many times the server fails to say whose a sign-in is.
        me_fails: u32,
        /// The person whose sign-ins it never names.
        nameless: Option<i64>,
        /// Each sandbox is an Amp orbs provider.
        providers: bool,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<World>>);

    fn login_of(user: i64) -> &'static str {
        match user {
            ALEX => "alex",
            BO => "bo",
            _ => "cara",
        }
    }

    fn json(status: u16, body: serde_json::Value) -> ResponseTemplate {
        ResponseTemplate::new(status).set_body_json(body)
    }

    fn refuse(status: u16, code: &str) -> ResponseTemplate {
        json(
            status,
            serde_json::json!({"error": {"code": code, "message": code, "retryable": false}}),
        )
    }

    fn machine(user: i64) -> serde_json::Value {
        serde_json::json!({
            "id": format!("m-{}", login_of(user)), "name": "dev 1", "state": "running",
            "template": {"id": "agent-browser"}, "spec": {"vcpus": 2, "memMiB": 4096},
            "orgId": format!("org-{user}")
        })
    }

    impl Respond for Fake {
        fn respond(&self, r: &Request) -> ResponseTemplate {
            let mut w = self.0.lock().unwrap();
            let path = r.url.path().trim_start_matches("/v1/").to_string();
            match path.as_str() {
                "auth/device" => {
                    return json(
                        200,
                        serde_json::json!({"deviceCode": "dc", "userCode": "ABCD-1234",
                            "verificationUri": "https://instabox.test/device",
                            "verificationUriComplete": "https://instabox.test/device?c=1",
                            "expiresIn": 10, "interval": 1}),
                    );
                }
                "auth/device/token" => {
                    let Some(user) = w.browser.take() else {
                        return refuse(400, "authorization_pending");
                    };
                    let t = w.give(user);
                    return json(200, serde_json::to_value(t).unwrap());
                }
                "auth/refresh" => return refuse(401, "unauthenticated"),
                _ => {}
            }
            let token = r
                .headers
                .get("authorization")
                .and_then(|h| h.to_str().ok())
                .and_then(|h| h.strip_prefix("Bearer "))
                .unwrap_or_default()
                .to_string();
            if path == "auth/logout" {
                w.sessions.remove(&token);
                w.logged_out.push(token);
                return ResponseTemplate::new(204);
            }
            let Some(&user) = w.sessions.get(&token) else {
                return refuse(401, "unauthenticated");
            };
            let own = format!("m-{}", login_of(user));
            let mut machine = machine(user);
            if w.providers {
                machine["metadata"] = serde_json::json!({"instabox-role": "amp-orb-provider"});
            }
            match path.as_str() {
                "me" if w.me_fails > 0 => {
                    w.me_fails -= 1;
                    refuse(503, "unavailable")
                }
                "me" if w.nameless == Some(user) => refuse(500, "internal"),
                "keys" => json(
                    200,
                    serde_json::json!({"key": format!("ibk_{}", login_of(user))}),
                ),
                "me" => json(
                    200,
                    serde_json::json!({"userId": user, "login": login_of(user),
                        "org": {"id": format!("org-{user}"), "name": login_of(user), "tier": "pro",
                                "kind": "personal"}}),
                ),
                "machines" => json(
                    200,
                    serde_json::json!({"machines": [machine], "nextCursor": null}),
                ),
                "templates" => json(200, serde_json::json!({"templates": []})),
                "snapshots" => json(200, serde_json::json!({"snapshots": []})),
                "orgs" => json(200, serde_json::json!({"orgs": []})),
                p if p == format!("machines/{own}") && r.method.as_str() == "DELETE" => json(
                    200,
                    serde_json::json!({"id": "op", "machineId": own, "type": "delete",
                        "state": "succeeded", "machine": machine}),
                ),
                p if p == format!("machines/{own}") => json(200, machine),
                p if p == format!("machines/{own}/exec") => json(
                    200,
                    serde_json::json!({"stdout": "", "stderr": "", "exitCode": 0}),
                ),
                p if p == format!("machines/{own}/ssh-tokens") => {
                    w.given += 1;
                    let token = format!("ibssh_{}{}", login_of(user), w.given);
                    json(
                        200,
                        serde_json::json!({"id": "k", "name": "x", "host": "ssh.example.test",
                            "port": 2222, "token": token, "background": true,
                            "command": format!("ssh -p 2222 {token}@ssh.example.test"),
                            "expiresAt": chrono::Utc::now() + chrono::Duration::days(30)}),
                    )
                }
                _ => refuse(404, "not_found"),
            }
        }
    }

    impl World {
        fn give(&mut self, user: i64) -> Tokens {
            self.given += 1;
            let access = format!("at-{}-{}", login_of(user), self.given);
            self.sessions.insert(access.clone(), user);
            serde_json::from_value(serde_json::json!({
                "accessToken": access, "refreshToken": format!("rt-{}", self.given),
                "accessExpiresAt": chrono::Utc::now() + chrono::Duration::hours(1),
                "refreshExpiresAt": chrono::Utc::now() + chrono::Duration::days(30)
            }))
            .unwrap()
        }
    }

    /// A sign-in store in a keychain that may be locked, or ask the user (`Computer`).
    struct Lockable {
        store: Arc<MemoryStore>,
        locked: Arc<AtomicBool>,
        id: String,
        closes: Arc<Mutex<Option<String>>>,
        keeps: Arc<AtomicBool>,
        asks: Arc<AtomicBool>,
        asks_read: Arc<AtomicBool>,
    }

    impl Lockable {
        fn open(&self) -> Result<&MemoryStore, String> {
            if self.locked.load(SeqCst) {
                return Err("the keychain is locked".into());
            }
            Ok(&self.store)
        }

        /// Not for ever: a test that fails meanwhile must end.
        fn wait(&self, asks: &AtomicBool) {
            for _ in 0..10_000 {
                if !asks.load(SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    impl TokenStore for Lockable {
        fn load(&self) -> Result<Option<Tokens>, String> {
            self.wait(&self.asks_read);
            if self
                .closes
                .lock()
                .unwrap()
                .take_if(|id| *id == self.id)
                .is_some()
            {
                return Err("the dialog was closed".into());
            }
            self.open()?.load()
        }
        fn save(&self, tokens: &Tokens) -> Result<(), String> {
            self.wait(&self.asks);
            self.open()?.save(tokens)
        }
        fn clear(&self) -> Result<(), String> {
            self.wait(&self.asks);
            if self.keeps.load(SeqCst) {
                return Err("the keychain keeps it".into());
            }
            self.open()?.clear()
        }
    }

    /// The MCP key, in a keychain that may give or delete nothing.
    struct Keys {
        store: MemoryKeyStore,
        locked: Arc<AtomicBool>,
        keeps: Arc<AtomicBool>,
    }

    impl KeyStore for Keys {
        fn load(&self) -> Result<Option<String>, String> {
            if self.locked.load(SeqCst) {
                return Err("the keychain is locked".into());
            }
            self.store.load()
        }
        fn save(&self, key: &str) -> Result<(), String> {
            self.store.save(key)
        }
        fn clear(&self) -> Result<(), String> {
            if self.keeps.load(SeqCst) {
                return Err("the keychain keeps it".into());
            }
            self.store.clear()
        }
    }

    /// A computer: what stays when the app quits.
    struct Computer {
        _server: MockServer,
        world: Fake,
        base: Url,
        dir: tempfile::TempDir,
        tokens: Arc<Mutex<HashMap<String, Arc<MemoryStore>>>>,
        ssh: Arc<Mutex<HashMap<String, Arc<MemorySshStore>>>>,
        connected: Arc<MemoryConnectedStore>,
        /// The keychain does not open.
        locked: Arc<AtomicBool>,
        /// The user closes the next dialog for the sign-in of this entry, and answers all others.
        closes: Arc<Mutex<Option<String>>>,
        /// The keychain deletes no sign-in, or no MCP key.
        keeps: Arc<AtomicBool>,
        keeps_key: Arc<AtomicBool>,
        /// The keychain asks the user, who has not answered, before it changes a sign-in, or
        /// before it gives one.
        asks: Arc<AtomicBool>,
        asks_read: Arc<AtomicBool>,
        /// `INSTABOX_API_KEY` is set.
        api_key: AtomicBool,
        /// Whose sandbox has an SSH host while they are signed in.
        with_host: Mutex<HashSet<i64>>,
        /// The states the UI got, and how often a core showed the popover.
        got: Arc<Mutex<Vec<AppState>>>,
        popped: Arc<Mutex<u32>>,
    }

    impl Computer {
        async fn new() -> Computer {
            let server = MockServer::start().await;
            let world = Fake::default();
            Mock::given(any())
                .respond_with(world.clone())
                .mount(&server)
                .await;
            Computer {
                base: Url::parse(&server.uri()).unwrap(),
                _server: server,
                world,
                dir: tempfile::tempdir().unwrap(),
                tokens: Arc::default(),
                ssh: Arc::default(),
                connected: Arc::default(),
                locked: Arc::default(),
                closes: Arc::default(),
                keeps: Arc::default(),
                keeps_key: Arc::default(),
                asks: Arc::default(),
                asks_read: Arc::default(),
                api_key: AtomicBool::default(),
                with_host: Mutex::default(),
                got: Arc::default(),
                popped: Arc::default(),
            }
        }

        fn file(&self) -> PathBuf {
            self.dir.path().join("config/accounts.json")
        }

        fn tokens_of(&self, id: &str) -> Arc<MemoryStore> {
            self.tokens
                .lock()
                .unwrap()
                .entry(id.into())
                .or_default()
                .clone()
        }

        fn ssh_of(&self, id: &str) -> Arc<MemorySshStore> {
            self.ssh
                .lock()
                .unwrap()
                .entry(id.into())
                .or_default()
                .clone()
        }

        /// The app starts, its cores without their timers.
        fn launch(&self) -> Arc<Accounts> {
            let (base, home) = (self.base.clone(), self.dir.path().to_path_buf());
            let (ssh, connected) = (self.ssh.clone(), self.connected.clone());
            let popped = self.popped.clone();
            let got = self.got.clone();
            let (tokens, locked) = (self.tokens.clone(), self.locked.clone());
            let (keeps, asks) = (self.keeps.clone(), self.asks.clone());
            let (closes, asks_read) = (self.closes.clone(), self.asks_read.clone());
            let (keeps_key, locks) = (self.keeps_key.clone(), self.locked.clone());
            Accounts::new(Parts {
                base: self.base.clone(),
                file: self.file(),
                build: Arc::new(move |seat: Seat| {
                    let store = ssh
                        .lock()
                        .unwrap()
                        .entry(seat.id.clone())
                        .or_default()
                        .clone();
                    let core = Core::new(
                        base.clone(),
                        Arc::new(Keys {
                            store: MemoryKeyStore::default(),
                            locked: locks.clone(),
                            keeps: keeps_key.clone(),
                        }),
                        store,
                        connected.clone(),
                        Arc::new(|_, _| Ok(())),
                        seat.emit,
                        home.clone(),
                    );
                    core.set_show_popover({
                        let (popped, shown) = (popped.clone(), seat.shown);
                        Arc::new(move || *popped.lock().unwrap() += u32::from(shown()))
                    });
                    core
                }),
                tokens: Arc::new(move |id: &str| {
                    Arc::new(Lockable {
                        store: tokens.lock().unwrap().entry(id.into()).or_default().clone(),
                        locked: locked.clone(),
                        id: id.into(),
                        closes: closes.clone(),
                        keeps: keeps.clone(),
                        asks: asks.clone(),
                        asks_read: asks_read.clone(),
                    })
                }),
                publish: Arc::new(move |s: &AppState| got.lock().unwrap().push(s.clone())),
                visible: Arc::new(|| true),
                api_key: self.api_key.load(SeqCst),
            })
        }

        /// The app starts and reads the saved sign-ins, as `start` does without the search for
        /// the ADEs' apps, which takes seconds.
        async fn launch_signed_in(&self) -> Arc<Accounts> {
            let accounts = self.launch();
            accounts.find_main(&accounts.main.lock().await, false).await;
            let ids: Vec<String> = accounts.lock().slots.iter().map(|s| s.id.clone()).collect();
            for id in ids {
                self.read(&accounts, &id).await;
            }
            accounts
        }

        /// Entry `id` is read from the keychain and refreshed once.
        async fn read(&self, accounts: &Accounts, id: &str) -> Arc<Core> {
            let core = accounts.named(id).unwrap();
            match Session::load(&self.base, (accounts.parts.tokens)(id), false) {
                Ok(Some(s)) => {
                    core.install_session(s, core.account());
                    core.refresh(true).await;
                }
                r => {
                    if r.is_err() {
                        core.keychain_refused(core.account());
                    }
                    core.begin_blank();
                }
            }
            core
        }

        /// `user` signs in on the screen that shows.
        async fn sign_in(&self, accounts: &Arc<Accounts>, user: i64) -> Res<()> {
            self.world.0.lock().unwrap().browser = Some(user);
            accounts.shown().sign_in(Provider::GitHub).await
        }

        /// `user` is signed in to `main`, as by an older release.
        fn sign_in_main(&self, user: i64) -> Tokens {
            let tokens = self.world.0.lock().unwrap().give(user);
            self.tokens_of(MAIN).save(&tokens).unwrap();
            tokens
        }

        /// An older release runs, which signs out who is in `main`, and `user` in.
        fn older_release(&self, user: i64) {
            if let Some(t) = self.tokens_of(MAIN).load().unwrap() {
                let mut w = self.world.0.lock().unwrap();
                w.sessions.remove(&t.access_token);
            }
            let main = self.saved().accounts.into_iter().find(|a| a.id == MAIN);
            if let Some(was) = main.and_then(|a| a.user_id) {
                ssh_config::remove_account(self.dir.path(), was, &[]).unwrap();
            }
            self.sign_in_main(user);
        }

        /// The app with alex, then bo, signed in; bo shows.
        async fn two(&self) -> Arc<Accounts> {
            let accounts = self.launch_signed_in().await;
            self.sign_in(&accounts, ALEX).await.unwrap();
            accounts.add().await.unwrap();
            self.sign_in(&accounts, BO).await.unwrap();
            accounts
        }

        /// The server ends every session of `user`.
        fn end(&self, user: i64) {
            self.world
                .0
                .lock()
                .unwrap()
                .sessions
                .retain(|_, u| *u != user);
        }

        /// What `accounts.json` says.
        fn saved(&self) -> Saved {
            read_saved(&self.file()).unwrap().unwrap_or_default()
        }

        fn saved_ids(&self) -> Vec<String> {
            self.saved().accounts.into_iter().map(|a| a.id).collect()
        }

        fn sessions_of(&self, user: i64) -> usize {
            let w = self.world.0.lock().unwrap();
            w.sessions.values().filter(|u| **u == user).count()
        }
    }

    /// The accounts in the list, as "login status", with a star on the one that shows.
    fn list(a: &Accounts) -> Vec<String> {
        let s = a.state();
        s.accounts
            .iter()
            .map(|v| {
                let star = if v.id == s.account_id { "*" } else { "" };
                format!("{star}{} {:?}", v.login.as_deref().unwrap_or("?"), v.status)
            })
            .collect()
    }

    fn id_of(a: &Accounts, login: &str) -> String {
        a.state()
            .accounts
            .into_iter()
            .find(|v| v.login.as_deref() == Some(login))
            .unwrap()
            .id
    }

    fn names(a: &Accounts) -> Vec<String> {
        a.state().sandboxes.into_iter().map(|s| s.id).collect()
    }

    pub(crate) async fn until(what: &str, f: impl Fn() -> bool) {
        for _ in 0..500 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never: {what}");
    }

    #[test]
    fn the_first_account_keeps_the_keychain_entries_of_older_releases() {
        for base in ["tokens", "ssh-tokens", "ssh-tokens-background", "mcp-key"] {
            assert_eq!(entry_name(base, MAIN), base);
        }
        let (a, b) = (new_id(), new_id());
        assert!(valid_id(&a) && valid_id(&b) && a != b, "{a} {b}");
        assert_eq!(entry_name("tokens", &a), format!("tokens-{a}"));
        // No id makes an entry of one kind the entry of another.
        assert!(!valid_id("background"));
        for bad in ["", "..", "a/b", "MAIN", "0123456789AB", "0123456789abc"] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_sign_in_of_a_release_with_one_account_stays() {
        let c = Computer::new().await;
        let saved = c.world.0.lock().unwrap().give(ALEX);
        c.tokens_of(MAIN).save(&saved).unwrap();
        assert!(!c.file().exists());
        let a = c.launch_signed_in().await;
        assert_eq!(list(&a), ["*alex SignedIn"]);
        assert_eq!(names(&a), ["m-alex"]);
        assert_eq!(a.state().account_id, MAIN);
        // And the list is saved now, with no secret in it.
        let file = std::fs::read_to_string(c.file()).unwrap();
        assert!(file.contains("alex") && !file.contains("at-alex"), "{file}");
    }

    #[tokio::test]
    async fn two_accounts_run_at_once_and_both_are_there_after_a_restart() {
        let c = Computer::new().await;
        let a = c.two().await;
        assert_eq!(list(&a), ["alex SignedIn", "*bo SignedIn"]);
        assert_eq!(names(&a), ["m-bo"]);
        let bo = id_of(&a, "bo");
        // The one that does not show is signed in and reads its own sandboxes.
        let alex = a.of_sandbox("m-alex").unwrap();
        assert!(!Arc::ptr_eq(&alex, &a.shown()));
        alex.refresh(true).await;
        assert!(alex.has_sandbox("m-alex") && !alex.has_sandbox("m-bo"));
        // Each has its own tokens.
        let saved = |id: &str| c.tokens_of(id).load().unwrap().unwrap().access_token;
        assert!(saved(MAIN).starts_with("at-alex"));
        assert!(saved(&bo).starts_with("at-bo"));

        a.switch(MAIN).await.unwrap();
        assert_eq!(list(&a), ["*alex SignedIn", "bo SignedIn"]);
        assert_eq!(names(&a), ["m-alex"]);
        assert!(c.world.0.lock().unwrap().logged_out.is_empty());

        a.switch(&bo).await.unwrap();
        drop(a);
        let a = c.launch_signed_in().await;
        assert_eq!(list(&a), ["alex SignedIn", "*bo SignedIn"]);
        assert_eq!(names(&a), ["m-bo"]);
        assert_eq!((c.sessions_of(ALEX), c.sessions_of(BO)), (1, 1));
    }

    #[tokio::test]
    async fn a_command_of_a_sandbox_runs_in_its_own_account() {
        let c = Computer::new().await;
        let a = c.two().await;
        // Bo shows. Alex's sandbox gets its login as alex, as after a switch while it ran.
        let command = a
            .of_sandbox("m-alex")
            .unwrap()
            .ssh_command("m-alex")
            .await
            .unwrap();
        assert!(command.contains("ibssh_alex"), "{command}");
        let command = a
            .of_sandbox("m-bo")
            .unwrap()
            .ssh_command("m-bo")
            .await
            .unwrap();
        assert!(command.contains("ibssh_bo"), "{command}");
        let has = |id: &str, m: &str| {
            let t = c.ssh_of(id).load(m, Kind::Ordinary).unwrap();
            t.is_some()
        };
        let bo = id_of(&a, "bo");
        assert!(has(MAIN, "m-alex") && !has(MAIN, "m-bo"));
        assert!(has(&bo, "m-bo") && !has(&bo, "m-alex"));
        // One no account has is nobody's. An only account answers for itself.
        assert_eq!(a.of_sandbox("m-none").err(), Some(account_changed()));
        a.sign_out(MAIN).await.unwrap();
        assert!(Arc::ptr_eq(&a.of_sandbox("m-none").unwrap(), &a.shown()));
    }

    #[tokio::test]
    async fn cancel_ends_the_sign_in_and_a_late_approval_signs_nobody_in() {
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        c.sign_in(&a, ALEX).await.unwrap();
        a.add().await.unwrap();
        let s = a.state();
        assert!(!s.signed_in && !s.starting && s.login.is_none());
        assert_eq!(s.accounts.len(), 1, "the new one is not in the list yet");
        // Add again shows the same sign-in.
        a.add().await.unwrap();
        assert_eq!(a.cores().len(), 2);

        let core = a.shown();
        let signing = tokio::spawn({
            let core = core.clone();
            async move { core.sign_in(Provider::GitHub).await }
        });
        until("the code shows", || a.state().sign_in_code.is_some()).await;
        assert_eq!(
            a.state().sign_in_url.as_deref(),
            Some("https://instabox.test/device?c=1")
        );
        a.cancel_add().await.unwrap();
        c.world.0.lock().unwrap().browser = Some(BO);
        // The user ended it, so it is no error on alex's screen.
        assert_eq!(signing.await.unwrap(), Ok(()));
        assert_eq!(list(&a), ["*alex SignedIn"]);
        assert_eq!(a.cores().len(), 1);
        assert_eq!(a.state().error, None);
        assert_eq!(c.sessions_of(BO), 0);
        // The next launch knows one account.
        assert_eq!(list(&*c.launch_signed_in().await), ["*alex SignedIn"]);
    }

    /// `main` is free, so each new account has that id.
    #[tokio::test]
    async fn a_sign_in_that_was_cancelled_is_not_of_the_next_one_with_its_id() {
        let c = Computer::new().await;
        let (a, _) = bo_alone(&c).await;
        a.add().await.unwrap();
        assert_eq!(a.state().account_id, MAIN);
        let (late, since) = (approved(&c, ALEX), a.shown().account());
        a.cancel_add().await.unwrap();
        a.add().await.unwrap();
        assert_eq!(a.state().account_id, MAIN);
        let r = a.place(MAIN, late, since).await.map(|_| ());
        assert_eq!(r, Err(account_changed()));
        assert_eq!(list(&a), ["bo SignedIn"]);
    }

    #[tokio::test]
    async fn a_second_sign_in_before_the_first_is_approved_shows_no_error() {
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        // The user clicked GitHub, then Google, and approves.
        let start = |provider| {
            let core = a.shown();
            tokio::spawn(async move { core.sign_in(provider).await })
        };
        let first = start(Provider::GitHub);
        until("the code shows", || a.state().sign_in_code.is_some()).await;
        let second = start(Provider::Google);
        c.world.0.lock().unwrap().browser = Some(ALEX);
        assert_eq!(first.await.unwrap(), Ok(()));
        assert_eq!(second.await.unwrap(), Ok(()));
        assert_eq!(list(&a), ["*alex SignedIn"]);
        assert_eq!(a.state().error, None);
        until("one session stays", || c.sessions_of(ALEX) == 1).await;
    }

    #[tokio::test]
    async fn a_second_sign_in_that_hits_another_account_names_the_one_that_was_wanted() {
        let c = Computer::new().await;
        let a = c.two().await;
        c.end(BO);
        a.shown().refresh(true).await;
        until("bo is signed out", || !a.state().signed_in).await;
        // The browser is still signed in as alex.
        let e = c.sign_in(&a, ALEX).await.unwrap_err();
        assert!(e.message.contains("To sign in bo, sign in again"), "{e:?}");
    }

    #[tokio::test]
    async fn a_user_who_is_here_already_is_not_added_twice() {
        let c = Computer::new().await;
        let a = c.two().await;
        a.add().await.unwrap();
        // The browser was still signed in as alex.
        let e = c.sign_in(&a, ALEX).await.unwrap_err();
        assert!(e.message.contains("already signed in as alex"), "{e:?}");
        let s = a.state();
        assert_eq!(s.error.as_ref(), Some(&e), "the sign-in shows why");
        assert!(!s.signed_in && s.sign_in_code.is_none() && s.sign_in_url.is_none());
        assert_eq!(list(&a), ["alex SignedIn", "bo SignedIn"]);
        // The new session ended on the server, and alex's own did not.
        until("the new session ends", || c.sessions_of(ALEX) == 1).await;
        a.of_sandbox("m-alex").unwrap().refresh(true).await;
        assert_eq!(list(&a), ["alex SignedIn", "bo SignedIn"]);
        // The same screen takes the next one.
        c.sign_in(&a, CARA).await.unwrap();
        assert_eq!(list(&a), ["alex SignedIn", "bo SignedIn", "*cara SignedIn"]);
        assert_eq!(a.state().error, None);
    }

    #[tokio::test]
    async fn an_account_whose_session_ended_stays_in_the_list_and_signs_in_again() {
        let c = Computer::new().await;
        let a = c.two().await;
        c.end(ALEX);
        a.of_sandbox("m-alex").unwrap().refresh(true).await;
        until("alex is signed out", || {
            list(&a) == ["alex SignedOut", "*bo SignedIn"]
        })
        .await;
        assert_eq!(names(&a), ["m-bo"], "bo's screen stays");

        // Somebody else signs in there: alex keeps the place in the list.
        a.switch(MAIN).await.unwrap();
        c.sign_in(&a, CARA).await.unwrap();
        assert_eq!(
            list(&a),
            ["alex SignedOut", "bo SignedIn", "*cara SignedIn"]
        );
        // Alex signs in on the screen of a new account: it is the same account as before.
        a.add().await.unwrap();
        c.sign_in(&a, ALEX).await.unwrap();
        assert_eq!(list(&a), ["*alex SignedIn", "bo SignedIn", "cara SignedIn"]);
        assert_eq!(id_of(&a, "alex"), MAIN);
        assert_eq!(names(&a), ["m-alex"]);
        assert_eq!(a.cores().len(), 3, "the new screen went");
        // After a restart too.
        let a = c.launch_signed_in().await;
        assert_eq!(list(&a), ["*alex SignedIn", "bo SignedIn", "cara SignedIn"]);
    }

    /// Alex and bo each have an SSH host, as Orca, Paseo, Rex and Herdr Desktop use.
    fn write_hosts(c: &Computer, a: &Accounts) {
        for user in [ALEX, BO] {
            let (id, token) = write_host(c, user);
            c.ssh_of(&id_of(a, login_of(user)))
                .save(&id, Kind::Background, &token)
                .unwrap();
        }
    }

    /// The SSH host of the sandbox of `user`, as an **Open in Orca** writes it.
    fn write_host(c: &Computer, user: i64) -> (String, SshToken) {
        let login = login_of(user);
        let token = serde_json::from_value(serde_json::json!({
            "id": "k", "name": "x", "host": "ssh.example.test", "port": 2222,
            "token": format!("ibssh_{login}"), "command": "",
            "expiresAt": chrono::Utc::now() + chrono::Duration::days(30)
        }))
        .unwrap();
        let id = format!("m-{login}");
        ssh_config::write_host(c.dir.path(), &id, "dev 1", &token, Some(user)).unwrap();
        (id, token)
    }

    fn hosts(c: &Computer) -> Vec<String> {
        ssh_config::hosts(c.dir.path())
            .unwrap()
            .into_iter()
            .map(|h| h.id)
            .collect()
    }

    /// All that lets the user in as alex and as bo: `~/.ssh/config`, the hosts file, the SSH
    /// tokens and the sign-in in the keychain, and the sessions the server knows.
    fn ways_in(c: &Computer, bo: &str) -> Vec<(String, String)> {
        let home = c.dir.path();
        let text = |p: PathBuf| std::fs::read_to_string(p).unwrap();
        let mut all = vec![
            ("config".into(), text(ssh_config::config_path(home))),
            ("hosts".into(), text(ssh_config::hosts_path(home))),
        ];
        for (id, m) in [(MAIN, "m-alex"), (bo, "m-bo")] {
            for kind in [Kind::Background, Kind::Ordinary] {
                let t = c.ssh_of(id).load(m, kind).unwrap().unwrap();
                let t = serde_json::to_string(&t).unwrap();
                all.push((format!("{m} {kind:?}"), t));
            }
            let t = c.tokens_of(id).load().unwrap().unwrap();
            all.push((format!("{id} sign-in"), serde_json::to_string(&t).unwrap()));
        }
        let w = c.world.0.lock().unwrap();
        let mut sessions: Vec<_> = w.sessions.iter().filter(|(_, u)| **u != CARA).collect();
        sessions.sort();
        all.push(("sessions".into(), format!("{sessions:?}")));
        all.push(("ended".into(), format!("{:?}", w.logged_out)));
        all
    }

    #[tokio::test]
    async fn a_switch_an_add_and_a_restart_change_no_ssh_host_token_or_session() {
        let c = Computer::new().await;
        let config = ssh_config::config_path(c.dir.path());
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "Host mine\n  HostName mine.example.test\n").unwrap();
        let a = c.two().await;
        write_hosts(&c, &a);
        let bo = id_of(&a, "bo");
        for m in ["m-alex", "m-bo"] {
            a.of_sandbox(m).unwrap().ssh_command(m).await.unwrap();
        }
        let before = ways_in(&c, &bo);
        let given = || c.world.0.lock().unwrap().given;
        let tokens = given();
        assert!(before[0].1.contains("Include") && before[0].1.contains("Host mine"));

        for id in [MAIN, &bo, MAIN] {
            a.switch(id).await.unwrap();
            // Both read their lists again, as their timers do, which renews and removes hosts.
            for m in ["m-alex", "m-bo"] {
                a.of_sandbox(m).unwrap().full_pass().await;
            }
            assert_eq!(ways_in(&c, &bo), before, "after a switch to {id}");
        }
        a.add().await.unwrap();
        a.cancel_add().await.unwrap();
        assert_eq!(ways_in(&c, &bo), before, "after an add that was cancelled");
        drop(a);
        let a = c.launch_signed_in().await;
        assert_eq!(ways_in(&c, &bo), before, "after a restart");
        assert_eq!(given(), tokens, "no new token was made");
        a.add().await.unwrap();
        c.sign_in(&a, CARA).await.unwrap();
        assert_eq!(ways_in(&c, &bo), before, "after a third account came");
    }

    #[tokio::test]
    async fn signing_one_account_out_leaves_everything_of_the_others() {
        let c = Computer::new().await;
        let a = c.two().await;
        write_hosts(&c, &a);
        let bo = id_of(&a, "bo");
        a.sign_out(&bo).await.unwrap();
        assert_eq!(list(&a), ["*alex SignedIn"]);
        assert_eq!(names(&a), ["m-alex"]);
        assert_eq!(hosts(&c), ["m-alex"]);
        let token = |id: &str, m: &str| c.ssh_of(id).load(m, Kind::Background).unwrap();
        assert!(token(MAIN, "m-alex").is_some() && token(&bo, "m-bo").is_none());
        assert!(c.tokens_of(MAIN).load().unwrap().is_some());
        assert!(c.tokens_of(&bo).load().unwrap().is_none());
        until("bo's session ends on the server", || c.sessions_of(BO) == 0).await;
        assert_eq!(c.sessions_of(ALEX), 1);
        // No state on the way showed a sign-in.
        let flashed = |s: &AppState| !s.signed_in && s.accounts.len() == 1;
        assert!(!c.got.lock().unwrap().iter().rev().take(3).any(flashed));

        // The last one: the sign-in shows, and nobody is in the list.
        a.sign_out(MAIN).await.unwrap();
        let s = a.state();
        assert!(!s.signed_in && s.accounts.is_empty());
        assert!(hosts(&c).is_empty());
        assert!(c.tokens_of(MAIN).load().unwrap().is_none());
        c.sign_in(&a, CARA).await.unwrap();
        assert_eq!(list(&a), ["*cara SignedIn"]);
    }

    #[tokio::test]
    async fn an_account_that_does_not_show_signs_out_without_a_switch() {
        let c = Computer::new().await;
        let a = c.two().await;
        a.sign_out(MAIN).await.unwrap();
        assert_eq!(list(&a), ["*bo SignedIn"]);
        // The free entries of the first account go to the next new one.
        a.add().await.unwrap();
        c.sign_in(&a, CARA).await.unwrap();
        assert_eq!(id_of(&a, "cara"), MAIN);
        assert!(c.tokens_of(MAIN).load().unwrap().is_some());
    }

    #[tokio::test]
    async fn a_session_that_ended_while_the_app_was_closed_takes_only_its_own_hosts() {
        let c = Computer::new().await;
        let a = c.two().await;
        write_hosts(&c, &a);
        drop(a);
        c.end(ALEX);
        let a = c.launch_signed_in().await;
        until("alex is signed out", || {
            list(&a) == ["alex SignedOut", "*bo SignedIn"]
        })
        .await;
        until("alex's host goes", || hosts(&c) == ["m-bo"]).await;
        // Remove takes it off the list.
        a.sign_out(MAIN).await.unwrap();
        assert_eq!(list(&a), ["*bo SignedIn"]);
        assert_eq!(hosts(&c), ["m-bo"]);
    }

    #[tokio::test]
    async fn a_list_that_cannot_be_read_is_left_alone() {
        let c = Computer::new().await;
        std::fs::create_dir_all(c.file().parent().unwrap()).unwrap();
        for bad in [
            "{ not json",
            r#"{"shown":"main","accounts":[{"id":"../x"}]}"#,
            r#"{"shown":"main","accounts":[{"id":"main"},{"id":"main"}]}"#,
        ] {
            std::fs::write(c.file(), bad).unwrap();
            let saved = c.world.0.lock().unwrap().give(ALEX);
            c.tokens_of(MAIN).save(&saved).unwrap();
            let a = c.launch();
            let error = a.state().error.unwrap().message;
            assert!(error.contains("accounts.json"), "{error}");
            a.shown().install_session(
                Session::load_from(&c.base, None, c.tokens_of(MAIN)).unwrap(),
                a.shown().account(),
            );
            a.shown().refresh(true).await;
            assert_eq!(list(&a), ["*alex SignedIn"], "the first account works");
            let e = a.add().await.unwrap_err();
            assert_eq!((e.kind, e.message), (ErrorKind::Other, error));
            assert_eq!(std::fs::read_to_string(c.file()).unwrap(), bad);
        }
    }

    #[tokio::test]
    async fn a_list_that_could_not_be_written_is_tried_again_with_the_next_state() {
        let c = Computer::new().await;
        let a = c.two().await;
        // A folder stands where the new file goes first.
        let blocked = c.file().with_extension("tmp");
        std::fs::create_dir(&blocked).unwrap();
        a.switch(MAIN).await.unwrap();
        assert_ne!(c.saved().shown.as_deref(), Some(MAIN));
        let says = || {
            let e = a.state().error.map(|e| e.message).unwrap_or_default();
            e.contains("Could not save the list of accounts")
        };
        assert!(says());
        // The user is told once.
        a.shown().settle(Ok(())).unwrap();
        a.shown().refresh(true).await;
        assert!(!says());
        std::fs::remove_dir(&blocked).unwrap();
        a.shown().settle(Ok(())).unwrap();
        a.shown().refresh(true).await;
        a.send(Some(MAIN));
        assert_eq!(c.saved().shown.as_deref(), Some(MAIN));
    }

    #[tokio::test]
    async fn a_sign_in_that_the_list_cannot_name_leaves_nothing_in_the_keychain() {
        let c = Computer::new().await;
        let blocked = c.file().with_extension("tmp");
        std::fs::create_dir_all(&blocked).unwrap();
        // Every launch finds the one in `main`.
        let a = c.launch_signed_in().await;
        approve(&c, &a, ALEX).await.unwrap();
        a.add().await.unwrap();
        let id = a.state().account_id;
        for _ in 0..2 {
            let e = approve(&c, &a, BO).await.unwrap_err();
            assert!(e.message.contains("Could not save the list of accounts"));
            assert_eq!(list(&a), ["alex SignedIn"]);
            assert_eq!(c.tokens_of(&id).load(), Ok(None));
            until("bo's session ends", || c.sessions_of(BO) == 0).await;
        }
        std::fs::remove_dir(&blocked).unwrap();
        approve(&c, &a, BO).await.unwrap();
        assert_eq!(c.saved_ids(), [MAIN, id.as_str()]);
        // One that the file names already can sign in again while it cannot be written.
        std::fs::create_dir(&blocked).unwrap();
        c.end(BO);
        a.shown().refresh(true).await;
        until("bo is signed out", || !a.state().signed_in).await;
        a.lock().saved.as_mut().unwrap().shown = None;
        approve(&c, &a, BO).await.unwrap();
        assert_eq!(list(&a), ["alex SignedIn", "*bo SignedIn"]);
    }

    #[tokio::test]
    async fn an_account_that_does_not_show_is_heard_only_through_the_list() {
        let c = Computer::new().await;
        let a = c.two().await;
        let alex = a.of_sandbox("m-alex").unwrap();
        alex.refresh(true).await;
        let sent = || c.got.lock().unwrap().len();
        let before = sent();
        alex.refresh(false).await;
        assert_eq!(sent(), before, "nothing the screen shows changed");
        // An error there marks it in the list, on bo's screen.
        let _ = alex.settle::<()>(Err(ErrorView::other("the install failed")));
        assert_eq!(sent(), before + 1);
        let s = c.got.lock().unwrap().last().unwrap().clone();
        assert_eq!((s.login.as_deref(), s.error.as_ref()), (Some("bo"), None));
        let marks: Vec<bool> = s.accounts.iter().map(|v| v.attention).collect();
        assert_eq!(marks, [true, false]);
        // So does one of an account that is signed out, as of a sign-in that failed there.
        c.end(ALEX);
        alex.refresh(true).await;
        until("alex is signed out", || !alex.glance().signed_in).await;
        assert!(a.state().accounts.iter().all(|v| !v.attention));
        let _ = alex.settle::<()>(Err(ErrorView::other("the sign-in failed")));
        assert!(a.state().accounts[0].attention);
        // Every state the UI got has a higher number than the one before.
        let seqs: Vec<u64> = c.got.lock().unwrap().iter().map(|s| s.seq).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
    }

    #[tokio::test]
    async fn a_switch_takes_the_pick_along_and_a_new_sign_in_what_is_known_of_this_computer() {
        use crate::ade::Ade;
        let c = Computer::new().await;
        let a = c.two().await;
        a.each(|c| c.set_start_at_login(true));
        a.shown().set_picked(Some(Ade::Orca));
        a.shown().set_screen(StepsShown::None);
        a.switch(MAIN).await.unwrap();
        assert!(a.state().start_at_login);
        assert_eq!(a.shown().picked(), Some(Ade::Orca));
        // A new account's sign-in knows them too.
        a.add().await.unwrap();
        assert!(a.state().start_at_login);
        assert!(!a.state().ades.is_empty());
        assert_eq!(a.switch("nobody").await.unwrap_err().kind, ErrorKind::Other);
        assert_eq!(*c.popped.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn the_proxies_see_every_account_but_a_new_sign_in() {
        let c = Computer::new().await;
        let a = c.launch();
        let source = a.for_proxies();
        let nobody = source();
        assert_eq!(nobody.len(), 1, "`main` may be anybody until it is read");
        assert!(nobody[0].user.is_none() && nobody[0].client.is_none());
        drop(a);
        let a = c.two().await;
        c.end(ALEX);
        a.of_sandbox("m-alex").unwrap().refresh(true).await;
        until("alex is signed out", || {
            list(&a) == ["alex SignedOut", "*bo SignedIn"]
        })
        .await;
        a.add().await.unwrap();
        let source = a.for_proxies();
        let seen: Vec<_> = source()
            .into_iter()
            .map(|p| (p.user, p.login, p.client.is_some()))
            .collect();
        assert_eq!(
            seen,
            [
                (Some(ALEX), Some("alex".into()), false),
                (Some(BO), Some("bo".into()), true)
            ]
        );
    }

    // ---- what an account must never lose, or take from another ----

    /// The session an approved device sign-in of `user` gives.
    fn approved(c: &Computer, user: i64) -> Session {
        let tokens = c.world.0.lock().unwrap().give(user);
        let store = Arc::new(MemoryStore::default());
        store.save(&tokens).unwrap();
        Session::load_from(&c.base, None, store).unwrap()
    }

    /// `user` approves the sign-in on the screen that shows, without the reads that follow it.
    async fn approve(c: &Computer, a: &Accounts, user: i64) -> Res<()> {
        let id = a.state().account_id;
        let since = a.shown().account();
        a.place(&id, approved(c, user), since).await.map(|_| ())
    }

    #[tokio::test]
    async fn a_sign_in_that_cannot_be_saved_keeps_the_ssh_hosts() {
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        c.sign_in(&a, ALEX).await.unwrap();
        write_host(&c, ALEX);
        drop(a);
        // The keychain is locked at the next launch, so the sign-in shows.
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        assert!(!a.state().signed_in);
        let e = c.sign_in(&a, ALEX).await.unwrap_err();
        assert!(e.message.contains("locked"), "{e:?}");
        assert_eq!(hosts(&c), ["m-alex"]);
        // Nor does one of a new account leave an entry.
        a.add().await.unwrap();
        approve(&c, &a, BO).await.unwrap_err();
        assert_eq!(list(&a), ["alex Unread"]);
        assert_eq!(c.saved_ids(), [MAIN]);
    }

    #[tokio::test]
    async fn an_approved_sign_in_stays_when_the_server_fails_for_a_moment() {
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        let fail = |times| c.world.0.lock().unwrap().me_fails = times;
        fail(2);
        c.sign_in(&a, ALEX).await.unwrap();
        assert_eq!(list(&a), ["*alex SignedIn"]);
        // With somebody else here, nobody is signed in before the server says who it is.
        a.add().await.unwrap();
        fail(100);
        let e = approve(&c, &a, BO).await.unwrap_err();
        assert_eq!(e.message, "unavailable");
        fail(0);
        assert_eq!(list(&a), ["alex SignedIn"]);
        until("bo's session ends", || c.sessions_of(BO) == 0).await;
        approve(&c, &a, BO).await.unwrap();
        assert_eq!(list(&a), ["alex SignedIn", "*bo SignedIn"]);
    }

    #[tokio::test]
    async fn a_sign_in_next_to_one_the_server_does_not_name_says_which_account_that_is() {
        for named_before in [true, false] {
            let c = Computer::new().await;
            let a = c.launch_signed_in().await;
            if named_before {
                approve(&c, &a, ALEX).await.unwrap();
            }
            c.world.0.lock().unwrap().nameless = Some(ALEX);
            if !named_before {
                approve(&c, &a, ALEX).await.unwrap();
            }
            let a = c.launch_signed_in().await;
            a.add().await.unwrap();
            let e = approve(&c, &a, BO).await.unwrap_err();
            let of = match named_before {
                true => "signed in as alex here",
                false => "signed in as the Unknown account here",
            };
            assert!(e.message.contains(of), "{e:?}");
            // One that a later sign-in replaced meanwhile has nothing to say.
            let (id, since) = (a.state().account_id, a.shown().account());
            a.shown().end_sign_in();
            let r = a.place(&id, approved(&c, BO), since).await.map(|_| ());
            assert_eq!(r, Err(account_changed()));
            // The way out that the error names.
            a.sign_out(MAIN).await.unwrap();
            approve(&c, &a, BO).await.unwrap();
            assert_eq!(list(&a), ["*bo SignedIn"]);
        }
    }

    #[tokio::test]
    async fn the_only_account_is_signed_in_before_the_server_names_it() {
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        c.world.0.lock().unwrap().me_fails = 100;
        approve(&c, &a, ALEX).await.unwrap();
        assert_eq!(list(&a), ["*? SignedIn"]);
        // While the keychain does not give that sign-in, another one does not take its place.
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        c.locked.store(false, SeqCst);
        assert!(!a.lock().main_unread);
        approve(&c, &a, BO).await.unwrap_err();
        assert_eq!(list(&a), ["*? Unread"]);
        assert_eq!(c.sessions_of(ALEX), 1);
        a.read_again().await;
        c.world.0.lock().unwrap().me_fails = 0;
        a.shown().refresh(true).await;
        assert_eq!(list(&a), ["*alex SignedIn"]);
        assert!(matches!(&c.saved().accounts[..], [a] if a.user_id == Some(ALEX)));
    }

    #[tokio::test]
    async fn every_sign_in_on_the_screen_of_an_ended_account_ends_with_the_first_one() {
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        c.sign_in(&a, ALEX).await.unwrap();
        let alex = a.shown();
        // It ends no account that is signed in.
        let count = alex.account();
        alex.end_sign_in();
        assert_eq!(alex.account(), count);
        c.end(ALEX);
        alex.refresh(true).await;
        until("alex is signed out", || !a.state().signed_in).await;
        let waits = tokio::spawn({
            let alex = alex.clone();
            async move { alex.sign_in(Provider::Google).await }
        });
        until("its code shows", || alex.state().sign_in_code.is_some()).await;
        // Cara signs in on the same screen, with the other button.
        approve(&c, &a, CARA).await.unwrap();
        assert_eq!(list(&a), ["alex SignedOut", "*cara SignedIn"]);
        assert_eq!(alex.state().sign_in_code, None);
        let ended = tokio::time::timeout(Duration::from_secs(5), waits).await;
        ended.expect("nobody waits for it").unwrap().unwrap();
    }

    #[tokio::test]
    async fn an_older_release_that_signed_somebody_in_to_main_is_taken_over() {
        let c = Computer::new().await;
        let a = c.two().await;
        write_host(&c, BO);
        drop(a);
        // It knows `main` only: alex signs out there, and bo signs in.
        c.sign_in_main(BO);
        let a = c.launch_signed_in().await;
        until("bo is there once", || list(&a) == ["*bo SignedIn"]).await;
        assert_eq!(id_of(&a, "bo"), MAIN);
        assert_eq!(hosts(&c), ["m-bo"], "the entry that went left them");
        until("its session ends", || c.sessions_of(BO) == 1).await;
        assert_eq!(c.saved_ids(), [MAIN]);

        // The list has no `main` any more, and the older release signs alex in there.
        a.add().await.unwrap();
        approve(&c, &a, CARA).await.unwrap();
        a.sign_out(MAIN).await.unwrap();
        drop(a);
        assert!(!c.saved_ids().contains(&MAIN.to_string()));
        c.sign_in_main(ALEX);
        let a = c.launch_signed_in().await;
        assert_eq!(list(&a), ["*cara SignedIn", "alex SignedIn"]);

        // The same with cara, whose own entry is read before `main`.
        a.sign_out(MAIN).await.unwrap();
        write_host(&c, CARA);
        drop(a);
        c.sign_in_main(CARA);
        let a = c.launch_signed_in().await;
        until("cara is there once", || list(&a) == ["*cara SignedIn"]).await;
        assert_eq!(hosts(&c), ["m-cara"]);
    }

    #[tokio::test]
    async fn a_second_entry_the_keychain_does_not_give_stays_until_it_can_be_ended() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        a.sign_out(MAIN).await.unwrap();
        drop(a);
        // An older release signed bo in to `main`. InstaADE learned that, and quit at once.
        c.sign_in_main(BO);
        let mut saved = c.saved();
        let mut main = saved.accounts[0].clone();
        main.id = MAIN.into();
        saved.accounts.insert(0, main);
        write_saved(&c.file(), &saved).unwrap();
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(list(&a), ["bo Unread", "*bo Unread"]);
        c.locked.store(false, SeqCst);
        approve(&c, &a, BO).await.unwrap();
        a.read_again().await;
        until("bo is there once", || list(&a) == ["*bo SignedIn"]).await;
        until("one session is left", || c.sessions_of(BO) == 1).await;
        let left = [MAIN, &bo].map(|id| c.tokens_of(id).load().unwrap().is_some());
        assert_eq!(left.iter().filter(|there| **there).count(), 1);
        drop(a);
        assert_eq!(list(&*c.launch_signed_in().await), ["*bo SignedIn"]);
    }

    #[tokio::test]
    async fn a_second_entry_stays_when_the_keychain_locks_before_it_can_be_ended() {
        let c = Computer::new().await;
        drop(c.two().await);
        c.sign_in_main(BO);
        let a = c.launch();
        for v in a.state().accounts {
            let core = a.named(&v.id).unwrap();
            let session = Session::load_from(&c.base, None, (a.parts.tokens)(&v.id)).unwrap();
            core.install_session(session, core.account());
        }
        c.locked.store(true, SeqCst);
        for core in a.cores() {
            core.refresh(true).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(list(&a), ["bo SignedIn", "*bo SignedIn"]);
        drop(a);
        c.locked.store(false, SeqCst);
        let a = c.launch_signed_in().await;
        until("bo is there once", || list(&a) == ["*bo SignedIn"]).await;
        until("one session is left", || c.sessions_of(BO) == 1).await;
    }

    /// How many accounts refresh on their timer.
    fn timers(a: &Accounts) -> usize {
        let runs = |s: &&Slot| s.timer.as_ref().is_some_and(|t| !t.is_finished());
        a.lock().slots.iter().filter(runs).count()
    }

    #[tokio::test]
    async fn a_second_entry_the_keychain_does_not_let_go_stays_until_it_can_be_ended() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        drop(a);
        c.sign_in_main(BO);
        c.keeps.store(true, SeqCst);
        c.keeps_key.store(true, SeqCst);
        let a = c.launch();
        a.start().await;
        let both = ["*bo SignedIn", "bo SignedOut"];
        until("the second one is out", || list(&a) == both).await;
        assert_eq!(timers(&a), 2, "it can be signed in to again");
        // Its MCP key needs the entry as its sign-in does.
        c.keeps.store(false, SeqCst);
        let a = c.launch_signed_in().await;
        until("its sign-in goes", || {
            c.tokens_of(&bo).load().unwrap().is_none()
        })
        .await;
        until("the entry stays", || list(&a) == both).await;
        c.keeps_key.store(false, SeqCst);
        let a = c.launch_signed_in().await;
        until("bo is there once", || list(&a) == ["*bo SignedIn"]).await;
    }

    #[tokio::test]
    async fn an_account_stays_in_the_list_while_the_keychain_keeps_any_secret_of_it() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        c.keeps_key.store(true, SeqCst);
        let e = a.sign_out(&bo).await.unwrap_err();
        assert_eq!(list(&a), ["*alex SignedIn", "bo SignedOut"]);
        assert_eq!(a.state().error, Some(e));
        assert!(!a.named(&bo).unwrap().state().keychain_refused);
        // Also after a restart, and then **Remove** works.
        let a = c.launch_signed_in().await;
        assert_eq!(list(&a), ["*alex SignedIn", "bo SignedOut"]);
        c.keeps_key.store(false, SeqCst);
        a.sign_out(&bo).await.unwrap();
        assert_eq!(list(&a), ["*alex SignedIn"]);
    }

    #[tokio::test]
    async fn an_account_found_at_launch_knows_what_is_known_of_this_computer() {
        let c = Computer::new().await;
        let a = c.two().await;
        a.sign_out(MAIN).await.unwrap();
        drop(a);
        c.sign_in_main(ALEX);
        let a = c.launch();
        // `setup` says it before the account is found.
        a.each(|c| c.set_start_at_login(true));
        a.find_main(&a.main.lock().await, false).await;
        assert!(a.named(MAIN).unwrap().state().start_at_login);
    }

    #[tokio::test]
    async fn a_failed_removal_of_a_signed_out_account_shows_on_the_next_one() {
        let c = Computer::new().await;
        let a = c.two().await;
        c.end(BO);
        a.shown().refresh(true).await;
        until("bo is signed out", || !a.state().signed_in).await;
        // Its SSH hosts cannot be removed: a folder is where their file belongs.
        std::fs::create_dir_all(ssh_config::hosts_path(c.dir.path())).unwrap();
        let e = a.sign_out(&id_of(&a, "bo")).await.unwrap_err();
        assert!(e.message.contains(".ssh"), "{e:?}");
        assert_eq!(list(&a), ["*alex SignedIn"]);
        assert_eq!(a.state().error, Some(e));
        // It is not tried again with every state, but it is at the next launch.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let sent = c.got.lock().unwrap().len();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(c.got.lock().unwrap().len(), sent);
        assert_eq!(c.saved().ended.len(), 1);
        std::fs::remove_dir(ssh_config::hosts_path(c.dir.path())).unwrap();
        write_host(&c, BO);
        let a = c.launch_signed_in().await;
        until("bo's host goes", || hosts(&c).is_empty()).await;
        until("nothing waits", || a.lock().ended.is_empty()).await;
    }

    #[tokio::test]
    async fn a_removal_that_works_clears_the_error_of_the_one_before_only() {
        let c = Computer::new().await;
        drop(c.two().await);
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        let bo = id_of(&a, "bo");
        a.switch(MAIN).await.unwrap();
        let e = a.sign_out(&bo).await.unwrap_err();
        assert_eq!(a.state().error, Some(e), "on the screen with the click");
        c.locked.store(false, SeqCst);
        a.sign_out(&bo).await.unwrap();
        assert_eq!(list(&a), ["*alex Unread"]);
        assert_eq!(a.state().error, None);

        // An error of the account that shows next is not of the removal.
        let c = Computer::new().await;
        let a = c.two().await;
        let failed = ErrorView::other("the install failed");
        let alex = a.of_sandbox("m-alex").unwrap();
        let _ = alex.settle::<()>(Err(failed.clone()));
        a.sign_out(&id_of(&a, "bo")).await.unwrap();
        assert_eq!(list(&a), ["*alex SignedIn"]);
        assert_eq!(a.state().error, Some(failed));
    }

    #[tokio::test]
    async fn the_api_key_of_a_user_who_is_here_ends_nothing_of_theirs() {
        let c = Computer::new().await;
        let a = c.two().await;
        write_host(&c, BO);
        let bo = id_of(&a, "bo");
        // `INSTABOX_API_KEY` of bo, in `main`, whose saved sign-in is alex's.
        let key = c.world.0.lock().unwrap().give(BO).access_token;
        let main = a.of_sandbox("m-alex").unwrap();
        main.merge_away().unwrap();
        let session = Session::load_from(&c.base, Some(key), c.tokens_of(MAIN)).unwrap();
        main.install_session(session, main.account());
        let alex = c.world.0.lock().unwrap().give(ALEX);
        c.tokens_of(MAIN).save(&alex).unwrap();
        let (id, token) = write_host(&c, ALEX);
        let ssh = c.ssh_of(MAIN);
        ssh.save(&id, Kind::Background, &token).unwrap();
        let count = main.account();
        main.refresh(true).await;
        until("bo is there once", || list(&a) == ["*bo SignedIn"]).await;
        assert!(main.account() > count, "its flows end");
        assert_eq!(id_of(&a, "bo"), bo);
        assert_eq!(hosts(&c), ["m-bo", "m-alex"]);
        assert!(c.tokens_of(MAIN).load().unwrap().is_some(), "alex's stay");
        assert!(ssh.load(&id, Kind::Background).unwrap().is_some());
    }

    #[tokio::test]
    async fn a_list_that_cannot_be_read_says_so_and_takes_no_account_it_cannot_list() {
        let c = Computer::new().await;
        std::fs::create_dir_all(c.file().parent().unwrap()).unwrap();
        std::fs::write(c.file(), "").unwrap();
        c.sign_in_main(ALEX);
        let a = c.launch_signed_in().await;
        let says = || a.state().error.unwrap().message.contains("accounts.json");
        assert_eq!(list(&a), ["*alex SignedIn"]);
        assert!(says(), "also after alex signed in");
        // The list may name accounts that have pairings: the proxies are told one is unknown.
        let proxies = (a.for_proxies())();
        assert!(
            proxies
                .iter()
                .any(|p| p.user.is_none() && p.client.is_none())
        );
        a.shown().settle(Ok(())).unwrap();
        assert!(says(), "and after an action");
        c.end(ALEX);
        a.shown().refresh(true).await;
        until("alex is signed out", || !a.state().signed_in).await;
        let e = approve(&c, &a, CARA).await.unwrap_err();
        assert!(e.message.contains("accounts.json"), "{e:?}");
        until("cara's session ends", || c.sessions_of(CARA) == 0).await;
        // Alex, who was here, signs in again.
        approve(&c, &a, ALEX).await.unwrap();
        assert_eq!(list(&a), ["*alex SignedIn"]);
        assert_eq!(std::fs::read_to_string(c.file()).unwrap(), "");
    }

    #[tokio::test]
    async fn an_account_finds_a_new_ade_version_itself_so_its_sandboxes_get_it() {
        use crate::ade::Ade;
        let c = Computer::new().await;
        let a = c.two().await;
        let known = |version: &str| {
            let mut s = AppState::default();
            s.set_desktop(Ade::T3, Some(version.into()));
            s
        };
        // Alex's account saw an update of T3 Code that bo's has not seen yet.
        a.of_sandbox("m-alex")
            .unwrap()
            .take_computer_facts(&known("0.1.11"));
        a.of_sandbox("m-bo")
            .unwrap()
            .take_computer_facts(&known("0.1.10"));
        for (id, version) in [(MAIN.to_string(), "0.1.11"), (id_of(&a, "bo"), "0.1.10")] {
            a.switch(&id).await.unwrap();
            let t3 = a.state().desktop(Ade::T3).map(str::to_string);
            assert_eq!(t3.as_deref(), Some(version), "or it finds no change");
        }
        // A sign-in takes them along: nothing there is to be brought in step.
        a.add().await.unwrap();
        assert_eq!(a.state().desktop(Ade::T3), Some("0.1.10"));
        approve(&c, &a, CARA).await.unwrap();
        assert_eq!(a.state().desktop(Ade::T3), Some("0.1.10"));
    }

    #[tokio::test]
    async fn the_orbs_provider_of_an_account_that_does_not_show_is_read_too() {
        let c = Computer::new().await;
        c.world.0.lock().unwrap().providers = true;
        let a = c.two().await;
        a.check_hidden_orbs().await;
        let provider = |m: &str| a.of_sandbox(m).unwrap().state().orbs.provider_id;
        assert_eq!(provider("m-alex").as_deref(), Some("m-alex"));
        assert_eq!(provider("m-bo"), None, "the UI reads the one that shows");
    }

    #[tokio::test]
    async fn a_command_of_a_screen_runs_in_its_account_or_not_at_all() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        a.switch(MAIN).await.unwrap();
        assert!(Arc::ptr_eq(
            &a.named(&bo).unwrap(),
            &a.of_sandbox("m-bo").unwrap()
        ));
        a.sign_out(&bo).await.unwrap();
        assert_eq!(a.named(&bo).err(), Some(account_changed()));
        // So does one of a sandbox whose account is gone, as from a tray menu that was open.
        a.add().await.unwrap();
        assert_eq!(a.of_sandbox("m-bo").err(), Some(account_changed()));
    }

    #[tokio::test]
    async fn the_mcp_server_of_one_account_is_not_said_to_be_of_another() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        a.add_mcp(MAIN, McpClient::Codex).await.unwrap();
        a.add_mcp(MAIN, McpClient::Codex).await.unwrap();
        let refused = async || {
            let e = a.add_mcp(&bo, McpClient::Codex).await.unwrap_err();
            assert!(e.message.contains("Codex") && e.message.contains("alex"));
        };
        refused().await;
        // Also when bo has a key too, for another client.
        let config = c.dir.path().join(".codex/config.toml");
        let alexs = std::fs::read(&config).unwrap();
        std::fs::remove_file(&config).unwrap();
        a.add_mcp(&bo, McpClient::Codex).await.unwrap();
        a.add_mcp(&bo, McpClient::Codex).await.unwrap();
        std::fs::write(&config, alexs).unwrap();
        refused().await;
        // Both at once: one adds it, and the other is told.
        std::fs::remove_file(&config).unwrap();
        let (alex, bo) = tokio::join!(
            a.add_mcp(MAIN, McpClient::Codex),
            a.add_mcp(&bo, McpClient::Codex)
        );
        assert!(alex.is_ok() != bo.is_ok(), "{alex:?} {bo:?}");
        // The keychain does not say whose key it is.
        c.locked.store(true, SeqCst);
        let e = a.add_mcp(&a.state().account_id, McpClient::Codex).await;
        let e = e.unwrap_err();
        assert_eq!(e.message, "keychain: the keychain is locked");
        assert_eq!(a.state().error, Some(e));
    }

    #[tokio::test]
    async fn an_mcp_server_that_waited_is_not_added_for_who_signed_in_meanwhile() {
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        c.sign_in(&a, ALEX).await.unwrap();
        let waits = a.mcp.lock().await;
        let adds = a.clone();
        let adds = tokio::spawn(async move { adds.add_mcp(MAIN, McpClient::Codex).await });
        tokio::task::yield_now().await;
        a.sign_out(MAIN).await.unwrap();
        c.sign_in(&a, CARA).await.unwrap();
        drop(waits);
        assert_eq!(adds.await.unwrap(), Err(account_changed()));
        assert_eq!(a.shown().mcp_key_in(McpClient::Codex).await, None);
    }

    #[tokio::test]
    async fn what_came_before_a_switch_does_not_hold_the_popover_after_it() {
        let c = Computer::new().await;
        let a = c.two().await;
        a.shown().hold_popover();
        assert!(a.shown().holds_popover());
        // An Open of alex's that the tray started while bo shows.
        a.of_sandbox("m-alex").unwrap().hold_popover();
        for id in [MAIN.to_string(), id_of(&a, "bo")] {
            a.switch(&id).await.unwrap();
            assert!(!a.shown().holds_popover(), "{id}");
        }
    }

    #[tokio::test]
    async fn an_account_that_a_sign_in_asked_for_its_user_renews_its_hosts_as_ever() {
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        c.sign_in(&a, ALEX).await.unwrap();
        write_host(&c, ALEX);
        c.world.0.lock().unwrap().me_fails = 1;
        let a = c.launch_signed_in().await;
        assert!(a.shown().glance().user.is_none());
        a.add().await.unwrap();
        approve(&c, &a, BO).await.unwrap();
        assert_eq!(list(&a), ["alex SignedIn", "*bo SignedIn"]);
        let token = || c.ssh_of(MAIN).load("m-alex", Kind::Background).unwrap();
        until("alex's host has a token", || token().is_some()).await;
    }

    #[tokio::test]
    async fn a_locked_launch_reads_the_sign_ins_again_once_the_keychain_is_unlocked() {
        let c = Computer::new().await;
        drop(c.two().await);
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        // The second time it is still locked.
        for _ in 0..2 {
            assert_eq!(list(&a), ["alex Unread", "*bo Unread"]);
            assert!(a.state().keychain_refused);
            a.read_again().await;
        }
        c.locked.store(false, SeqCst);
        a.read_again().await;
        assert_eq!(list(&a), ["alex SignedIn", "*bo SignedIn"]);
        assert!(!a.state().keychain_refused);
        holds(&c, &a, "a sign-in that was read again").await;
    }

    #[tokio::test]
    async fn a_change_while_a_sign_in_is_read_again_leaves_nobody_between() {
        let c = Computer::new().await;
        drop(c.two().await);
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        let bo = id_of(&a, "bo");
        // Its sign-out fails while the keychain asks, so the sign-in is still there.
        assert!(a.named(&bo).unwrap().read_again());
        a.sign_out(&bo).await.unwrap_err();
        assert_eq!(list(&a), ["*alex Unread", "bo Unread"]);
        // Cara signs in on the screen of alex, and then the keychain gives alex's.
        let alex = a.shown();
        assert!(alex.read_again());
        let since = alex.account();
        c.locked.store(false, SeqCst);
        approve(&c, &a, CARA).await.unwrap();
        assert_eq!(list(&a), ["alex Starting", "bo Unread", "*cara SignedIn"]);
        let saved = Session::load(&c.base, (a.parts.tokens)(MAIN), false).unwrap();
        assert!(alex.install_session(saved.unwrap(), since));
        a.read_again().await;
        assert_eq!(list(&a), ["alex SignedIn", "bo SignedIn", "*cara SignedIn"]);
    }

    #[tokio::test]
    async fn try_again_leaves_who_signed_in_meanwhile_alone() {
        let c = Computer::new().await;
        drop(c.two().await);
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        c.locked.store(false, SeqCst);
        // Bo signs in, and what was of the one before does not go.
        c.keeps_key.store(true, SeqCst);
        let _ = approve(&c, &a, BO).await;
        assert_eq!(list(&a), ["alex Unread", "*bo SignedIn"]);
        assert!(!a.shown().glance().unread);
        // Nor does a read that the keychain refuses only now say anything of bo.
        a.shown().keychain_refused(a.shown().account());
        assert!(!a.shown().glance().unread);
        a.read_again().await;
        assert_eq!(list(&a), ["alex SignedIn", "*bo SignedIn"]);
    }

    #[tokio::test]
    async fn try_again_ends_a_second_entry_and_reads_only_what_was_not_read() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        a.sign_out(MAIN).await.unwrap();
        drop(a);
        // An older release signed bo in to `main` too, and the keychain gives only that one.
        c.sign_in_main(BO);
        let a = c.launch();
        a.find_main(&a.main.lock().await, false).await;
        c.read(&a, MAIN).await;
        c.locked.store(true, SeqCst);
        c.read(&a, &bo).await;
        a.tidy().await;
        assert_eq!(list(&a), ["*bo Unread", "bo SignedIn"]);
        // Bo is here already, whichever entry is the first.
        let e = approve(&c, &a, BO).await.unwrap_err();
        assert!(e.message.contains("already signed in as bo"), "{e:?}");
        c.locked.store(false, SeqCst);
        a.read_again().await;
        until("bo is there once", || list(&a) == ["*bo SignedIn"]).await;
        // A sign-in that came to `main` since the launch is for the next one.
        a.add().await.unwrap();
        c.sign_in(&a, ALEX).await.unwrap();
        a.sign_out(MAIN).await.unwrap();
        c.sign_in_main(CARA);
        a.read_again().await;
        assert_eq!(list(&a), ["*alex SignedIn"]);
    }

    #[tokio::test]
    async fn the_t3_proxies_start_after_a_locked_launch_too() {
        use crate::t3proxy::hub::{Instabox, MemoryTokenStore, TokenStore as _, quiet_port};
        use crate::t3proxy::{Gate, Hub, runtime};
        let case = async |how: &str| {
            let c = Computer::new().await;
            drop(c.two().await);
            c.locked.store(true, SeqCst);
            let a = match how {
                "launch" => c.launch(),
                _ => c.launch_signed_in().await,
            };
            let record = runtime::Record {
                id: "m-bo".into(),
                port: quiet_port(),
                upstream_url: "http://127.0.0.1:9".into(),
                account: Some(BO),
                ..runtime::Record::default()
            };
            let dir = c.dir.path().join("t3");
            let path = runtime::record_path(&dir.join("m-bo"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, serde_json::to_vec(&record).unwrap()).unwrap();
            let tokens = Arc::new(MemoryTokenStore::default());
            let control = Arc::new(Instabox::new(a.for_proxies()));
            let hub = Hub::new(dir, control, tokens.clone(), Default::default(), true);
            a.each(|core| core.set_t3_proxy(hub.clone(), Gate::Any));
            hub.start_saved().await;
            assert!(hub.runtime("m-bo").await.is_none());
            let token = r#"{"kind":"bearer","token":"tttttttttttttttttt"}"#;
            tokens.save("m-bo", token).unwrap();
            c.locked.store(false, SeqCst);
            match how {
                // Only the dialog for its token was closed.
                "launch" => a.start().await,
                "Try again" => a.read_again().await,
                _ => c.sign_in(&a, BO).await.unwrap(),
            }
            assert!(hub.runtime("m-bo").await.is_some(), "{how}");
        };
        tokio::join!(case("launch"), case("Try again"), case("sign in"));
    }

    #[tokio::test]
    async fn a_sign_in_that_is_gone_is_not_one_the_keychain_keeps() {
        let c = Computer::new().await;
        let a = c.two().await;
        let (bo, since) = (a.shown(), a.shown().account());
        a.sign_out(&id_of(&a, "bo")).await.unwrap();
        // The read that began before it ends now.
        bo.keychain_refused(since);
        assert!(!bo.glance().unread);
        // Alex, who was not read, goes too, and only the MCP key stays.
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        c.locked.store(false, SeqCst);
        c.keeps_key.store(true, SeqCst);
        a.sign_out(MAIN).await.unwrap_err();
        assert!(!a.state().keychain_refused);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_quit_while_the_keychain_asks_loses_no_sign_in_that_was_to_go() {
        let case = async |second: bool| {
            let c = Computer::new().await;
            let a = c.two().await;
            let bo = id_of(&a, "bo");
            drop(a);
            if second {
                c.sign_in_main(BO);
            }
            let a = c.launch();
            c.locked.store(!second, SeqCst);
            c.read(&a, &bo).await;
            c.locked.store(false, SeqCst);
            // The keychain asks before it lets bo's go: a **Remove**, or a second entry of bo.
            c.asks.store(true, SeqCst);
            c.read(&a, MAIN).await;
            let ends = a.clone();
            let ends = tokio::spawn(async move {
                match second {
                    false => ends.sign_out(&id_of(&ends, "bo")).await,
                    true => Ok(()),
                }
            });
            tokio::time::sleep(Duration::from_millis(200)).await;
            a.named(MAIN).unwrap().refresh(true).await;
            let (saved, listed) = (c.tokens_of(&bo).load(), c.saved_ids().contains(&bo));
            c.asks.store(false, SeqCst);
            ends.await.unwrap().unwrap();
            let one = [MAIN.to_string()];
            until("bo's entry is gone", || c.saved_ids() == one).await;
            saved.unwrap().is_some() && listed
        };
        assert_eq!(tokio::join!(case(false), case(true)), (true, true));
    }

    #[tokio::test]
    async fn remove_after_a_locked_launch_ends_the_saved_sign_in_too() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        drop(a);
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        assert_eq!(list(&a), ["alex Unread", "*bo Unread"]);
        c.locked.store(false, SeqCst);
        // Bo signs in again in place of the one that was not read, and alex goes.
        approve(&c, &a, BO).await.unwrap();
        a.sign_out(MAIN).await.unwrap();
        until("one session is left", || {
            c.sessions_of(ALEX) + c.sessions_of(BO) == 1
        })
        .await;
        assert!(c.tokens_of(MAIN).load().unwrap().is_none());
        a.sign_out(&bo).await.unwrap();
        drop(a);
        assert_eq!(list(&*c.launch_signed_in().await), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_sign_out_while_the_saved_sign_in_is_read_ends_it_for_good() {
        let c = Computer::new().await;
        drop(c.two().await);
        let a = c.launch();
        assert_eq!(list(&a), ["alex Starting", "*bo Starting"]);
        a.sign_out(MAIN).await.unwrap();
        drop(a);
        until("alex's session ends", || c.sessions_of(ALEX) == 0).await;
        assert_eq!(list(&*c.launch_signed_in().await), ["*bo SignedIn"]);
    }

    #[tokio::test]
    async fn a_second_entry_whose_session_ended_leaves_the_ssh_hosts_to_the_first() {
        for main_is in [BO, CARA] {
            let c = Computer::new().await;
            let a = c.two().await;
            let bo = id_of(&a, "bo");
            drop(a);
            write_host(&c, BO);
            // An older release signs somebody in to `main`, and the session of bo's own entry
            // ends meanwhile. That entry is read first.
            c.end(BO);
            c.sign_in_main(main_is);
            let a = c.launch();
            for id in [bo.as_str(), MAIN] {
                assert_eq!(hosts(&c), ["m-bo"], "nobody knows yet who is in `main`");
                let core = c.read(&a, id).await;
                until("its session is known", || {
                    core.glance().signed_in == (id == MAIN)
                })
                .await;
            }
            if main_is == BO {
                until("bo is there once", || list(&a) == ["*bo SignedIn"]).await;
                assert_eq!(hosts(&c), ["m-bo"]);
            } else {
                until("bo's go", || hosts(&c).is_empty()).await;
                assert_eq!(list(&a), ["cara SignedIn", "*bo SignedOut"]);
            }
        }
    }

    #[tokio::test]
    async fn the_ssh_hosts_of_a_user_stay_for_their_entry_that_is_not_read_yet() {
        for signs_out in [false, true] {
            let c = Computer::new().await;
            let a = c.two().await;
            let bo = id_of(&a, "bo");
            drop(a);
            write_host(&c, BO);
            // An older release signed bo in to `main`, which is read and named first.
            let tokens = c.sign_in_main(BO);
            let a = c.launch();
            let main = c.read(&a, MAIN).await;
            assert_eq!(list(&a), ["bo SignedIn", "*bo Starting"]);
            if signs_out {
                a.sign_out(MAIN).await.unwrap();
            } else {
                let ended = &tokens.access_token;
                c.world.0.lock().unwrap().sessions.remove(ended);
                main.refresh(true).await;
                until("its session is over", || !main.glance().signed_in).await;
            }
            c.read(&a, &bo).await;
            until("bo is there once", || list(&a) == ["*bo SignedIn"]).await;
            assert_eq!(hosts(&c), ["m-bo"]);
            // They go with the last entry of bo.
            a.sign_out(&bo).await.unwrap();
            assert!(hosts(&c).is_empty());
        }
    }

    #[tokio::test]
    async fn the_ssh_hosts_of_a_user_stay_for_main_that_is_not_read_yet() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        drop(a);
        write_host(&c, BO);
        // An older release signed bo in to `main`, which the list has as alex.
        c.sign_in_main(BO);
        let a = c.launch();
        c.read(&a, &bo).await;
        a.sign_out(&bo).await.unwrap();
        assert_eq!(hosts(&c), ["m-bo"], "`main` may be bo");
        c.read(&a, MAIN).await;
        until("nothing waits", || a.lock().ended.is_empty()).await;
        assert_eq!(list(&a), ["*bo SignedIn"]);
        assert_eq!(hosts(&c), ["m-bo"]);
    }

    #[tokio::test]
    async fn who_main_is_comes_from_the_server_not_from_the_list() {
        // An older release signed bo in to `main`, which the list has as alex.
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        c.sign_in(&a, ALEX).await.unwrap();
        drop(a);
        c.end(ALEX);
        c.sign_in_main(BO);
        let a = c.launch();
        c.world.0.lock().unwrap().me_fails = 1;
        c.read(&a, MAIN).await;
        assert_eq!(list(&a), ["*alex SignedIn"], "the server did not say yet");
        // So alex is not here already.
        a.add().await.unwrap();
        c.sign_in(&a, ALEX).await.unwrap();
        assert_eq!(list(&a), ["bo SignedIn", "*alex SignedIn"]);

        // The list has two of alex, and one is bo.
        let alex = id_of(&a, "alex");
        drop(a);
        let mut saved = c.saved();
        for account in &mut saved.accounts {
            (account.user_id, account.login) = (Some(ALEX), Some("alex".into()));
        }
        write_saved(&c.file(), &saved).unwrap();
        let a = c.launch();
        c.read(&a, &alex).await;
        c.world.0.lock().unwrap().me_fails = 1;
        let main = c.read(&a, MAIN).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(list(&a), ["alex SignedIn", "*alex SignedIn"]);
        main.refresh(true).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(list(&a), ["bo SignedIn", "*alex SignedIn"]);
        assert_eq!((c.sessions_of(ALEX), c.sessions_of(BO)), (1, 1));
    }

    #[tokio::test]
    async fn a_sign_out_takes_the_host_of_an_older_release_of_its_own_sandbox_only() {
        let c = Computer::new().await;
        let a = c.two().await;
        for user in [ALEX, BO] {
            let (id, token) = write_host(&c, user);
            ssh_config::remove_host(c.dir.path(), &id).unwrap();
            ssh_config::write_host(c.dir.path(), &id, "dev", &token, None).unwrap();
        }
        a.sign_out(&id_of(&a, "bo")).await.unwrap();
        assert_eq!(hosts(&c), ["m-alex"]);
    }

    #[tokio::test]
    async fn the_ssh_hosts_of_an_ended_session_go_also_after_a_quit() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        write_host(&c, BO);
        // One host is of an older release: it names no account.
        let (id, token) = write_host(&c, ALEX);
        let home = c.dir.path();
        ssh_config::remove_host(home, &id).unwrap();
        ssh_config::write_host(home, &id, "dev", &token, None).unwrap();
        // The session of bo ends while the server does not say who the other one is.
        drop(a);
        let a = c.launch();
        let core = c.read(&a, &bo).await;
        c.world.0.lock().unwrap().me_fails = 100;
        c.read(&a, MAIN).await;
        c.end(BO);
        core.refresh(true).await;
        until("bo is signed out", || !core.glance().signed_in).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(hosts(&c).len(), 2);
        assert_eq!(c.saved().ended.len(), 1);
        drop(a);
        c.world.0.lock().unwrap().me_fails = 0;
        let a = c.launch_signed_in().await;
        until("bo's go", || hosts(&c) == ["m-alex"]).await;
        until("nothing waits", || a.lock().ended.is_empty()).await;
        assert_eq!(c.saved().ended, []);
        assert_eq!(list(&a), ["alex SignedIn", "*bo SignedOut"]);
    }

    /// Bo alone, whose entry has an id of its own.
    async fn bo_alone(c: &Computer) -> (Arc<Accounts>, String) {
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        a.sign_out(MAIN).await.unwrap();
        (a, bo)
    }

    #[tokio::test]
    async fn an_account_that_the_server_does_not_name_keeps_its_entry_while_the_keychain_is_locked()
    {
        // A sign-in that is not saved leaves the one before it in the keychain.
        let c = Computer::new().await;
        drop(bo_alone(&c).await);
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        c.world.0.lock().unwrap().me_fails = 100;
        approve(&c, &a, BO).await.unwrap_err();
        assert_eq!(list(&a), ["*bo Unread"]);
        c.locked.store(false, SeqCst);
        c.world.0.lock().unwrap().me_fails = 0;
        assert_eq!(list(&*c.launch_signed_in().await), ["*bo SignedIn"]);

        // A sign-out, or an end on the server, that the keychain does not take.
        let c = Computer::new().await;
        let (mut a, bo) = bo_alone(&c).await;
        for signs_out in [false, true] {
            c.end(BO);
            a.shown().refresh(true).await;
            until("bo is signed out", || !a.state().signed_in).await;
            c.world.0.lock().unwrap().me_fails = 100;
            approve(&c, &a, BO).await.unwrap();
            c.locked.store(true, SeqCst);
            if signs_out {
                a.sign_out(&bo).await.unwrap_err();
            } else {
                c.end(BO);
                a.shown().refresh(true).await;
                until("it is over", || !a.state().signed_in).await;
            }
            c.locked.store(false, SeqCst);
            c.world.0.lock().unwrap().me_fails = 0;
            assert_eq!(c.saved_ids(), [bo.as_str()]);
            a = c.launch_signed_in().await;
            until("the next launch ends it", || list(&a).is_empty()).await;
            assert!(c.tokens_of(&bo).load().unwrap().is_none());
            // A sign-in that is not saved then makes no entry.
            c.locked.store(true, SeqCst);
            approve(&c, &a, BO).await.unwrap_err();
            c.locked.store(false, SeqCst);
            assert!(list(&a).is_empty());
            c.sign_in(&a, BO).await.unwrap();
        }

        // An older release signed cara in, whose session ended before this one read it.
        drop(a);
        c.sign_in_main(CARA);
        c.end(CARA);
        let a = c.launch_signed_in().await;
        until("cara leaves no entry", || a.cores().len() == 1).await;
        assert_eq!(list(&a), ["*bo SignedIn"]);
    }

    #[tokio::test]
    async fn the_ssh_hosts_of_the_user_before_go_when_a_sign_in_without_a_name_takes_the_place() {
        for (next, left) in [(CARA, vec![]), (ALEX, vec!["m-alex"])] {
            let c = Computer::new().await;
            let a = c.launch_signed_in().await;
            c.sign_in(&a, ALEX).await.unwrap();
            write_host(&c, ALEX);
            // A saved sign-in that was not read keeps its place: this may be somebody else.
            c.locked.store(true, SeqCst);
            let a = c.launch_signed_in().await;
            c.locked.store(false, SeqCst);
            c.world.0.lock().unwrap().me_fails = 100;
            approve(&c, &a, next).await.unwrap_err();
            assert_eq!(list(&a), ["*alex Unread"]);
            a.read_again().await;
            assert_eq!(list(&a), ["*alex SignedIn"]);
            // Somebody took the sign-in out of the keychain while the app was closed.
            c.tokens_of(MAIN).clear().unwrap();
            let a = c.launch_signed_in().await;
            assert_eq!(list(&a), ["*alex SignedOut"]);
            c.world.0.lock().unwrap().me_fails = 100;
            // One that is not saved takes no place.
            c.locked.store(true, SeqCst);
            approve(&c, &a, next).await.unwrap_err();
            c.locked.store(false, SeqCst);
            assert_eq!(list(&a), ["*alex SignedOut"]);
            assert_eq!(a.lock().ended, []);
            approve(&c, &a, next).await.unwrap();
            assert_eq!(hosts(&c), ["m-alex"], "the server did not say who it is");
            c.world.0.lock().unwrap().me_fails = 0;
            a.shown().refresh(true).await;
            until("nobody's wait", || a.lock().ended.is_empty()).await;
            assert_eq!(hosts(&c), left);
        }
    }

    /// The keychain is locked at the launch, and `main` is somebody else than the list says.
    #[tokio::test]
    async fn main_may_be_anybody_while_the_keychain_did_not_give_it() {
        // Bo has two entries, and signs out of one.
        for listed in [true, false] {
            let c = Computer::new().await;
            let a = c.two().await;
            let bo = id_of(&a, "bo");
            if !listed {
                a.sign_out(MAIN).await.unwrap();
            }
            write_host(&c, BO);
            c.sign_in_main(BO);
            c.locked.store(true, SeqCst);
            let a = c.launch_signed_in().await;
            c.locked.store(false, SeqCst);
            // The user does not answer the dialog for `main` meanwhile.
            let _asks = a.main.lock().await;
            if !listed {
                a.add().await.unwrap();
                assert_ne!(a.state().account_id, MAIN, "it may be somebody's");
            }
            a.switch(&bo).await.unwrap();
            approve(&c, &a, BO).await.unwrap();
            a.sign_out(&bo).await.unwrap();
            assert_eq!(hosts(&c), ["m-bo"]);
            let a = c.launch_signed_in().await;
            until("bo is in main", || list(&a) == ["*bo SignedIn"]).await;
            assert_eq!(hosts(&c), ["m-bo"]);
        }

        // A sign-out that the keychain takes leaves nobody there, and no host waits.
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        c.sign_in(&a, ALEX).await.unwrap();
        write_host(&c, ALEX);
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        c.locked.store(false, SeqCst);
        assert_eq!(hosts(&c), ["m-alex"]);
        a.sign_out(MAIN).await.unwrap();
        assert!(hosts(&c).is_empty());

        // The list has bo twice, and `main` is cara.
        let c = Computer::new().await;
        drop(bo_alone(&c).await);
        let mut saved = c.saved();
        let main = SavedAccount {
            id: MAIN.into(),
            ..saved.accounts[0].clone()
        };
        saved.accounts.insert(0, main);
        write_saved(&c.file(), &saved).unwrap();
        c.sign_in_main(CARA);
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        c.locked.store(false, SeqCst);
        approve(&c, &a, BO).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(list(&a), ["bo Unread", "*bo SignedIn"]);
        let a = c.launch_signed_in().await;
        until("cara is in main", || {
            list(&a) == ["cara SignedIn", "*bo SignedIn"]
        })
        .await;
    }

    #[tokio::test]
    async fn removing_an_account_ends_its_t3_pairings_and_keeps_their_ports() {
        use crate::t3proxy::hub::{Instabox, MemoryTokenStore, TokenStore as _, quiet_port};
        use crate::t3proxy::{Gate, Hub, runtime};
        let c = Computer::new().await;
        let a = c.two().await;
        let dir = c.dir.path().join("t3");
        let tokens = Arc::new(MemoryTokenStore::default());
        let control = Arc::new(Instabox::new(a.for_proxies()));
        let hub = Hub::new(
            dir.clone(),
            control,
            tokens.clone(),
            Default::default(),
            true,
        );
        a.each(|core| core.set_t3_proxy(hub.clone(), Gate::Any));
        let pairings = [("m-bo", BO), ("m-alex", ALEX)];
        for (id, user) in pairings {
            let record = runtime::Record {
                id: id.into(),
                port: quiet_port(),
                upstream_url: "http://127.0.0.1:9".into(),
                account: Some(user),
                ..runtime::Record::default()
            };
            let path = runtime::record_path(&dir.join(id));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, serde_json::to_vec(&record).unwrap()).unwrap();
            std::fs::write(dir.join(id).join("chats"), "cached").unwrap();
            let token = r#"{"kind":"bearer","token":"tttttttttttttttttt"}"#;
            tokens.save(id, token).unwrap();
        }
        hub.start_saved().await;
        assert!(hub.runtime("m-bo").await.is_some());

        a.sign_out(&id_of(&a, "bo")).await.unwrap();

        assert!(hub.runtime("m-bo").await.is_none());
        assert!(tokens.load("m-bo").unwrap().is_none());
        assert!(!dir.join("m-bo").join("chats").exists());
        assert!(runtime::record_path(&dir.join("m-bo")).exists());
        // What is alex's stays as it was.
        assert!(hub.runtime("m-alex").await.is_some());
        assert!(tokens.load("m-alex").unwrap().is_some());
        assert!(dir.join("m-alex").join("chats").exists());
    }

    #[tokio::test]
    async fn a_t3_pairing_stays_while_the_server_did_not_say_who_main_is() {
        use crate::t3proxy::{hub::Instabox, runtime::Control, runtime::ControlError};
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        c.sign_in(&a, ALEX).await.unwrap();
        c.sign_in_main(BO);
        let a = c.launch();
        c.world.0.lock().unwrap().me_fails = 1;
        let main = c.read(&a, MAIN).await;
        for named in [false, true] {
            assert_eq!(main.glance().user.is_some(), named);
            // The saved record of the pairing names alex.
            let control = Instabox::new(a.for_proxies());
            control.set_owner("m-alex", ALEX);
            let e = control.machine("m-alex").await.unwrap_err();
            assert!(!matches!(e, ControlError::Gone), "{named}: {e:?}");
            main.refresh(true).await;
        }
    }

    #[tokio::test]
    async fn the_last_account_whose_sign_in_the_keychain_keeps_is_not_forgotten() {
        for (read, kept, now) in [
            (false, "*bo Unread", "*bo SignedIn"),
            (true, "*bo SignedOut", "*bo SignedOut"),
        ] {
            let c = Computer::new().await;
            let a = c.two().await;
            let bo = id_of(&a, "bo");
            a.sign_out(MAIN).await.unwrap();
            drop(a);
            c.locked.store(!read, SeqCst);
            let a = c.launch_signed_in().await;
            c.locked.store(true, SeqCst);
            let e = a.sign_out(&bo).await.unwrap_err();
            assert_eq!(list(&a), [kept]);
            assert_eq!(a.state().error, Some(e));
            drop(a);
            c.locked.store(false, SeqCst);
            let a = c.launch_signed_in().await;
            until("the next launch knows bo", || list(&a) == [now]).await;
            a.sign_out(&bo).await.unwrap();
            assert!(c.tokens_of(&bo).load().unwrap().is_none());
            until("its session ends", || c.sessions_of(BO) == 0).await;
        }
    }

    #[tokio::test]
    async fn an_account_whose_sign_in_the_keychain_keeps_stays_in_the_list_to_be_removed() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        drop(a);
        c.locked.store(true, SeqCst);
        let a = c.launch_signed_in().await;
        assert_eq!(list(&a), ["alex Unread", "*bo Unread"]);
        let e = a.sign_out(&bo).await.unwrap_err();
        assert_eq!(list(&a), ["*alex Unread", "bo Unread"]);
        assert_eq!(a.state().error, Some(e), "where the user is now");
        drop(a);
        c.locked.store(false, SeqCst);
        // Nothing of it is lost, and it can go now.
        let a = c.launch_signed_in().await;
        assert_eq!(list(&a), ["*alex SignedIn", "bo SignedIn"]);
        a.sign_out(&bo).await.unwrap();
        assert_eq!(list(&a), ["*alex SignedIn"]);
        until("bo's session ends", || c.sessions_of(BO) == 0).await;
        assert!(c.tokens_of(&bo).load().unwrap().is_none());
    }

    #[tokio::test]
    async fn a_new_account_does_not_take_the_place_of_the_api_key() {
        let c = Computer::new().await;
        let a = c.two().await;
        a.sign_out(MAIN).await.unwrap();
        drop(a);
        c.api_key.store(true, SeqCst);
        let a = c.launch();
        a.add().await.unwrap();
        assert_ne!(a.state().account_id, MAIN);
    }

    #[tokio::test]
    async fn an_account_the_server_did_not_name_stays_in_the_list_until_it_is_removed() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        a.sign_out(MAIN).await.unwrap();
        c.end(BO);
        a.shown().refresh(true).await;
        until("bo is signed out", || !a.state().signed_in).await;
        c.world.0.lock().unwrap().me_fails = 100;
        approve(&c, &a, BO).await.unwrap();
        assert_eq!(list(&a), ["*? SignedIn"]);
        drop(a);
        // The keychain is locked at the next launch.
        c.locked.store(true, SeqCst);
        drop(c.launch_signed_in().await);
        c.locked.store(false, SeqCst);
        c.world.0.lock().unwrap().me_fails = 0;
        assert_eq!(c.saved_ids(), [bo.as_str()]);
        let a = c.launch_signed_in().await;
        assert_eq!(list(&a), ["*bo SignedIn"]);
        a.sign_out(&bo).await.unwrap();
        assert!(c.saved_ids().is_empty());
    }

    #[tokio::test]
    async fn a_pairing_is_not_gone_while_the_account_it_may_be_of_is_not_read() {
        use crate::t3proxy::{hub::Instabox, runtime::Control, runtime::ControlError};
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        a.sign_out(MAIN).await.unwrap();
        drop(a);
        let saved = c.saved();
        // An older release signs alex in to `main`, and pairs a sandbox. It writes no account.
        c.sign_in_main(ALEX);
        for found in [true, false] {
            write_saved(&c.file(), &saved).unwrap();
            let a = c.launch();
            // The user does not answer when the keychain asks for `main` again.
            let asks = a.main.lock().await;
            c.locked.store(!found, SeqCst);
            a.find_main(&asks, false).await;
            c.locked.store(false, SeqCst);
            c.read(&a, &bo).await;
            let control = Instabox::new(a.for_proxies());
            let r = control.machine("m-alex").await;
            // An account that is found is signed in at once.
            assert_eq!(r.is_ok(), found, "{r:?}");
            assert!(!matches!(r, Err(ControlError::Gone)), "{r:?}");
        }
    }

    #[tokio::test]
    async fn a_sandbox_deleted_here_is_gone_for_its_proxy_also_while_somebody_is_signed_out() {
        use crate::t3proxy::hub::{Instabox, MemoryTokenStore, TokenStore, quiet_port};
        use crate::t3proxy::{Gate, Hub, runtime, runtime::Control, runtime::ControlError};
        /// The keychain, which may be locked.
        #[derive(Default)]
        struct Tokens(MemoryTokenStore, AtomicBool);
        impl Tokens {
            fn open(&self) -> Result<&MemoryTokenStore, String> {
                (!self.1.load(SeqCst))
                    .then_some(&self.0)
                    .ok_or("locked".into())
            }
        }
        impl TokenStore for Tokens {
            fn load(&self, id: &str) -> Result<Option<String>, String> {
                self.open()?.load(id)
            }
            fn save(&self, id: &str, token: &str) -> Result<(), String> {
                self.open()?.save(id, token)
            }
            fn remove(&self, id: &str) -> Result<(), String> {
                self.open()?.remove(id)
            }
        }
        let c = Computer::new().await;
        let a = c.two().await;
        c.end(BO);
        a.shown().refresh(true).await;
        until("bo is signed out", || !a.state().signed_in).await;
        let control = Arc::new(Instabox::new(a.for_proxies()));
        let dir = c.dir.path().join("t3");
        let tokens = Arc::new(Tokens::default());
        let hub = Hub::new(
            dir.clone(),
            control.clone(),
            tokens.clone(),
            Default::default(),
            true,
        );
        a.each(|core| core.set_t3_proxy(hub.clone(), Gate::Any));
        assert!(control.machine("m-alex").await.is_ok());
        // Its proxy runs, or could not start since the keychain is locked, which it may still be
        // at the delete.
        for (runs, removes) in [(true, true), (false, true), (false, false)] {
            let record = runtime::Record {
                id: "m-alex".into(),
                port: quiet_port(),
                upstream_url: "http://127.0.0.1:9".into(),
                account: Some(ALEX),
                ..runtime::Record::default()
            };
            let path = runtime::record_path(&dir.join("m-alex"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
            let token = r#"{"kind":"bearer","token":"tttttttttttttttttt"}"#;
            tokens.save("m-alex", token).unwrap();
            tokens.1.store(!runs, SeqCst);
            hub.start_saved().await;
            assert_eq!(hub.runtime("m-alex").await.is_some(), runs);
            tokens.1.store(!removes, SeqCst);
            let alex = a.of_sandbox("m-alex").unwrap();
            alex.delete("m-alex").await.unwrap();
            let read = control.machine("m-alex").await;
            assert!(matches!(read, Err(ControlError::Gone)), "{read:?}");
            // Nothing is left that the next launch would start.
            assert!(hub.runtime("m-alex").await.is_none() && !path.exists());
            tokens.1.store(false, SeqCst);
            assert_eq!(tokens.load("m-alex").unwrap().is_none(), removes);
            alex.refresh(true).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_orbs_provider_of_a_hidden_account_is_read_before_the_launch_ends() {
        let c = Computer::new().await;
        c.world.0.lock().unwrap().providers = true;
        drop(c.two().await);
        let a = c.launch();
        // What asks who is in `main` waits, as while the keychain shows its dialog.
        let _asks = a.main.lock().await;
        let starts = tokio::spawn({
            let a = a.clone();
            async move { a.start().await }
        });
        let alex = a.named(MAIN).unwrap();
        // It looks for the ADEs on this computer first, which can take a while.
        let read = async {
            while alex.state().orbs.provider_id.is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let read = tokio::time::timeout(Duration::from_secs(60), read).await;
        read.expect("alex's orbs provider is read");
        assert!(!starts.is_finished());
        starts.abort();
    }

    /// The real `start`, with its search for the ADEs and its timers.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn start_runs_every_account_whichever_shows() {
        let c = Computer::new().await;
        c.world.0.lock().unwrap().providers = true;
        drop(c.two().await);
        let a = c.launch();
        a.start().await;
        assert_eq!(list(&a), ["alex SignedIn", "*bo SignedIn"]);
        assert_eq!(timers(&a), 2);
        let alex = a.named(MAIN).unwrap();
        until("alex's orbs provider is read", || {
            alex.state().orbs.provider_id.is_some()
        })
        .await;
        a.sign_out(MAIN).await.unwrap();
        a.add().await.unwrap();
        assert_eq!(timers(&a), 2);
        // The next launch has a locked keychain, so nobody knows who is in `main` either.
        c.locked.store(true, SeqCst);
        let a = c.launch();
        a.start().await;
        let g = a.shown().glance();
        assert!(!g.starting && g.unread && a.lock().main_unread);
        // An older release signed cara in there.
        c.locked.store(false, SeqCst);
        c.sign_in_main(CARA);
        a.read_again().await;
        assert_eq!(list(&a), ["*bo SignedIn", "cara SignedIn"]);
        assert_eq!(timers(&a), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_dialog_closed_before_the_others_were_answered_hides_no_account() {
        let c = Computer::new().await;
        let a = c.two().await;
        let bo = id_of(&a, "bo");
        a.sign_out(MAIN).await.unwrap();
        drop(a);
        let saved = c.saved();
        // The user closes the dialog that asks who is in `main`: nobody, or an older release's cara.
        for cara in [false, true] {
            if cara {
                c.sign_in_main(CARA);
            }
            *c.closes.lock().unwrap() = Some(MAIN.into());
            let a = c.launch();
            a.start().await;
            let both = ["*bo SignedIn", "cara SignedIn"];
            assert_eq!(list(&a), both[..1 + usize::from(cara)]);
            assert_eq!(timers(&a), 1 + usize::from(cara));
            assert!(!a.lock().main_unread);
        }
        // It is refused each time, so its place in the list has **Try again**.
        for cara in [true, false] {
            write_saved(&c.file(), &saved).unwrap();
            if !cara {
                c.tokens_of(MAIN).clear().unwrap();
            }
            let a = c.launch();
            c.read(&a, &bo).await;
            c.locked.store(true, SeqCst);
            a.find_main(&a.main.lock().await, false).await;
            assert_eq!(list(&a), ["*bo SignedIn"]);
            a.read_again().await;
            assert_eq!(list(&a), ["*bo SignedIn", "? Unread"]);
            assert_eq!(c.got.lock().unwrap().last().unwrap().accounts.len(), 2);
            a.switch(MAIN).await.unwrap();
            assert!(a.state().keychain_refused);
            c.locked.store(false, SeqCst);
            a.read_again().await;
            // With nobody there, bo shows again and not a sign-in nobody asked for.
            let right: &[&str] = match cara {
                true => &["bo SignedIn", "*cara SignedIn"],
                false => &["*bo SignedIn"],
            };
            until("the list is right", || list(&a) == right).await;
            until("no other core is left", || a.cores().len() == right.len()).await;
        }
    }

    /// The last account that needs the keychain gets a new sign-in or goes, and no screen has
    /// **Try again** then.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn who_is_in_main_is_asked_again_also_without_a_click_on_try_again() {
        let case = async |signs_out: bool, cara: bool| {
            let c = Computer::new().await;
            let (a, bo) = bo_alone(&c).await;
            drop(a);
            write_host(&c, BO);
            if cara {
                c.sign_in_main(CARA);
            }
            c.locked.store(true, SeqCst);
            let a = c.launch_signed_in().await;
            assert_eq!(list(&a), ["*bo Unread"]);
            assert!(a.lock().main_unread);
            c.locked.store(false, SeqCst);
            if signs_out {
                a.sign_out(&bo).await.unwrap();
            } else {
                approve(&c, &a, BO).await.unwrap();
            }
            until("the keychain said it", || !a.lock().main_unread).await;
            drop(a.main.lock().await);
            let all = ["*bo SignedIn", "cara SignedIn"];
            let left = &all[usize::from(signs_out)..1 + usize::from(cara)];
            assert_eq!(list(&a), left, "{signs_out} {cara}");
            // Bo's SSH hosts wait no longer.
            let want = if signs_out { vec![] } else { vec!["m-bo"] };
            until("the hosts are right", || hosts(&c) == want).await;
        };
        tokio::join!(
            case(false, false),
            case(false, true),
            case(true, false),
            case(true, true)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_question_who_is_in_main_holds_up_no_change_of_the_list() {
        let c = Computer::new().await;
        let (a, _) = bo_alone(&c).await;
        // An older release signed cara in, and the user does not answer the keychain yet.
        c.sign_in_main(CARA);
        c.asks_read.store(true, SeqCst);
        let finds = a.clone();
        let finds = tokio::spawn(async move {
            let one = finds.main.lock().await;
            finds.find_main(&one, false).await.is_some()
        });
        until("the keychain asks", || a.lock().main_unread).await;
        // Whom the server does not name may be who is in `main`.
        c.world.0.lock().unwrap().me_fails = 100;
        assert!(!a.lock().takes_unnamed());
        a.add().await.unwrap();
        approve(&c, &a, ALEX).await.unwrap_err();
        c.world.0.lock().unwrap().me_fails = 0;
        assert_ne!(a.state().account_id, MAIN, "its sign-in is not read yet");
        approve(&c, &a, ALEX).await.unwrap();
        assert_eq!(list(&a), ["bo SignedIn", "*alex SignedIn"]);
        c.asks_read.store(false, SeqCst);
        assert!(finds.await.unwrap());
        c.read(&a, MAIN).await;
        let all = ["bo SignedIn", "*alex SignedIn", "cara SignedIn"];
        assert_eq!(list(&a), all);
    }

    /// The keychain kept a secret of an account that ended before the server named its user.
    #[tokio::test]
    async fn an_entry_of_nobody_goes_once_the_keychain_keeps_nothing_of_it() {
        // Alex is here too, or not, and that entry shows, or not.
        for (alex, shows) in [(true, false), (true, true), (false, true)] {
            let c = Computer::new().await;
            drop(c.two().await);
            let mut saved = c.saved();
            saved.accounts.retain(|a| alex || a.id != MAIN);
            let bo = saved.accounts.last_mut().unwrap();
            (bo.user_id, bo.login) = (None, None);
            c.tokens_of(&bo.id).clear().unwrap();
            if !alex {
                c.tokens_of(MAIN).clear().unwrap();
            }
            saved.shown = Some(if shows { bo.id.clone() } else { MAIN.into() });
            write_saved(&c.file(), &saved).unwrap();
            c.keeps_key.store(true, SeqCst);
            let a = c.launch_signed_in().await;
            a.tidy().await;
            let both = match shows {
                true => ["alex SignedIn", "*? SignedOut"],
                false => ["*alex SignedIn", "? SignedOut"],
            };
            assert_eq!(list(&a), both[usize::from(!alex)..]);
            assert_eq!(c.saved_ids().len(), saved.accounts.len());
            c.keeps_key.store(false, SeqCst);
            let a = c.launch_signed_in().await;
            a.tidy().await;
            assert_eq!(list(&a), ["*alex SignedIn"][usize::from(!alex)..]);
            assert_eq!(c.saved_ids(), [MAIN][usize::from(!alex)..]);
            assert_eq!(a.cores().len(), 1);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_sign_in_where_nobody_knows_who_is_there_ends_no_sign_in_of_theirs() {
        let c = Computer::new().await;
        let (a, bo) = bo_alone(&c).await;
        drop(a);
        // An older release signed cara in, and the keychain does not say so.
        c.sign_in_main(CARA);
        let a = c.launch();
        c.read(&a, &bo).await;
        c.locked.store(true, SeqCst);
        a.find_main(&a.main.lock().await, false).await;
        a.read_again().await;
        a.switch(MAIN).await.unwrap();
        c.locked.store(false, SeqCst);
        approve(&c, &a, ALEX).await.unwrap();
        assert_eq!(list(&a), ["bo SignedIn", "? Unread", "*alex SignedIn"]);
        a.read_again().await;
        let all = ["bo SignedIn", "cara SignedIn", "*alex SignedIn"];
        assert_eq!(list(&a), all);
        assert_eq!(c.sessions_of(CARA), 1);
    }

    /// The first sign-in waits for the server to say whose it is, and the second one is there.
    #[tokio::test]
    async fn a_sign_in_that_a_later_one_replaced_shows_no_error() {
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        let (first, since) = (approved(&c, ALEX), a.shown().account());
        a.shown().end_sign_in();
        c.world.0.lock().unwrap().me_fails = 100;
        let r = a.place(MAIN, first, since).await.map(|_| ());
        assert_eq!(r, Err(account_changed()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_click_while_the_keychain_asks_loses_no_account() {
        let c = Computer::new().await;
        let a = c.launch_signed_in().await;
        c.sign_in(&a, ALEX).await.unwrap();
        a.add().await.unwrap();
        // The keychain asks the user before it saves bo's sign-in, and they click Cancel first.
        c.asks.store(true, SeqCst);
        let (id, since) = (a.state().account_id, a.shown().account());
        let (saves, bo) = (a.clone(), approved(&c, BO));
        let saves = tokio::spawn(async move { saves.place(&id, bo, since).await.map(|_| ()) });
        until("it is being saved", || a.changes.try_lock().is_err()).await;
        // The app may quit once the keychain has it, so the list on disk names its entry first.
        until("the entry is there", || c.saved_ids().len() == 2).await;
        assert_eq!(c.saved().shown.as_deref(), Some(MAIN));
        assert_eq!(list(&a), ["alex SignedIn"]);
        let cancels = a.clone();
        let cancels = tokio::spawn(async move { cancels.cancel_add().await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        c.asks.store(false, SeqCst);
        cancels.await.unwrap().unwrap();
        saves.await.unwrap().unwrap();
        assert_eq!(list(&a), ["alex SignedIn", "*bo SignedIn"]);
        holds(&c, &a, "a Cancel that came late").await;
    }

    /// Everything that must hold whenever nothing runs: each account is one user's, each signed
    /// in with its own saved tokens, nothing is saved and nobody is signed in on the server but
    /// for an account in the list, and the SSH hosts are those of the accounts signed in.
    async fn holds(c: &Computer, a: &Accounts, after: &str) {
        let user = |login: &str| [ALEX, BO, CARA].into_iter().find(|u| login_of(*u) == login);
        let s = a.state();
        let mut users: Vec<i64> = Vec::new();
        let mut signed_in: Vec<i64> = Vec::new();
        for v in &s.accounts {
            let u = user(v.login.as_deref().unwrap_or("?")).expect(after);
            assert!(!users.contains(&u), "{after}: one user twice, {s:?}");
            users.push(u);
            let saved = c.tokens_of(&v.id).load().unwrap();
            assert_eq!(
                saved.is_some(),
                v.status == AccountStatus::SignedIn,
                "{after}"
            );
            if let Some(t) = saved {
                let w = c.world.0.lock().unwrap();
                assert_eq!(w.sessions.get(&t.access_token), Some(&u), "{after}");
                signed_in.push(u);
            }
        }
        let listed = |id: &str| s.accounts.iter().any(|v| v.id == id);
        let stores: Vec<_> = c.tokens.lock().unwrap().clone().into_iter().collect();
        for (id, store) in stores {
            assert!(
                listed(&id) || store.load().unwrap().is_none(),
                "{after}: {id}"
            );
        }
        let blank = a.cores().len() - s.accounts.len();
        assert_eq!(blank, usize::from(!listed(&s.account_id)), "{after}");
        assert_eq!(s.signed_in, a.shown().glance().signed_in, "{after}");
        let mut saved = c.saved_ids();
        saved.retain(|id| !listed(id));
        assert_eq!(saved, Vec::<String>::new(), "{after}: accounts.json");
        signed_in.sort_unstable();
        until(after, || {
            let mut on_server: Vec<i64> = c
                .world
                .0
                .lock()
                .unwrap()
                .sessions
                .values()
                .copied()
                .collect();
            on_server.sort_unstable();
            on_server == signed_in
        })
        .await;
        let mut want: Vec<String> = signed_in
            .iter()
            .filter(|u| c.with_host.lock().unwrap().contains(u))
            .map(|u| format!("m-{}", login_of(*u)))
            .collect();
        want.sort_unstable();
        until(&format!("{after}: the SSH hosts {want:?}"), || {
            let mut hosts = hosts(c);
            hosts.sort_unstable();
            hosts == want
        })
        .await;
    }

    /// People click in any order, also two things at once, sessions end and the app restarts, also
    /// with a locked keychain or after an older release signed somebody in to `main`.
    async fn anything_goes(seed: u64, steps: usize) {
        #[derive(Debug, Clone)]
        enum Do {
            Add,
            Cancel,
            Switch(String),
            SignOut(String),
            Approve(i64),
            TryAgain,
        }
        let c = Computer::new().await;
        let mut a = c.launch_signed_in().await;
        let mut n = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut roll = move |to: usize| {
            n ^= n << 13;
            n ^= n >> 7;
            n ^= n << 17;
            usize::try_from(n % to as u64).unwrap()
        };
        let mut log: Vec<String> = Vec::new();
        // Who must be in the list: all who were in it when nothing ran, but for those who went
        // since.
        let mut must: HashSet<String> = HashSet::new();
        for _ in 0..steps {
            let before = a.state().accounts;
            let ids: Vec<String> = before.iter().map(|v| v.id.clone()).collect();
            let any = |roll: &mut dyn FnMut(usize) -> usize| {
                let id = ids.get(roll(3)).cloned().unwrap_or_else(|| MAIN.into());
                match roll(9) {
                    0 | 1 => Do::Add,
                    2 => Do::Cancel,
                    3 => Do::Switch(id),
                    4 => Do::SignOut(id),
                    5 => Do::TryAgain,
                    _ => Do::Approve([ALEX, BO, CARA][roll(3)]),
                }
            };
            let run = |what: Do| {
                let a = a.clone();
                // A sign-in begins on the screen the user sees, and only where nobody is.
                let core = a.shown();
                let (id, since) = (a.state().account_id, core.account());
                let session = match (&what, core.glance().signed_in) {
                    (Do::Approve(user), false) => Some(approved(&c, *user)),
                    _ => None,
                };
                tokio::spawn(async move {
                    match what {
                        Do::Add => drop(a.add().await),
                        Do::Cancel => drop(a.cancel_add().await),
                        Do::Switch(id) => drop(a.switch(&id).await),
                        Do::SignOut(id) => drop(a.sign_out(&id).await),
                        Do::TryAgain => a.read_again().await,
                        Do::Approve(_) => {
                            if let Some(s) = session {
                                drop(a.place(&id, s, since).await);
                            }
                        }
                    }
                })
            };
            match roll(10) {
                0 | 1 => {
                    let older = [ALEX, BO, CARA].get(roll(6)).copied();
                    let locked = roll(2) == 0;
                    log.push(format!("restart after {older:?}, locked: {locked}"));
                    drop(a);
                    if let Some(user) = older {
                        let main = c.saved().accounts.into_iter().find(|a| a.id == MAIN);
                        if let Some(login) = main.and_then(|a| a.login) {
                            must.remove(&login);
                        }
                        c.older_release(user);
                    }
                    c.locked.store(locked, SeqCst);
                    a = c.launch_signed_in().await;
                }
                2 => {
                    let user = [ALEX, BO, CARA][roll(3)];
                    log.push(format!("the session of {} ends", login_of(user)));
                    c.end(user);
                    for core in a.cores() {
                        core.refresh(false).await;
                    }
                    until("it is noticed", || {
                        let live = a.state().accounts.into_iter().filter(|v| {
                            v.status == AccountStatus::SignedIn
                                && v.login.as_deref() == Some(login_of(user))
                        });
                        live.count() == 0
                    })
                    .await;
                }
                _ => {
                    let (x, y) = (any(&mut roll), any(&mut roll));
                    let fails = [0, 0, 1, 9][roll(4)];
                    c.world.0.lock().unwrap().me_fails = fails;
                    log.push(format!("{x:?} with {y:?}, {fails} without a name"));
                    for what in [&x, &y] {
                        match what {
                            Do::SignOut(id) => {
                                let who = before.iter().find(|v| v.id == *id);
                                if let Some(login) = who.and_then(|v| v.login.as_ref()) {
                                    must.remove(login);
                                }
                            }
                            // A concurrent sign-out may leave only the account being
                            // replaced before a sign-in without a name finishes.
                            Do::Approve(_) if fails > 0 && !a.shown().glance().signed_in => {
                                let id = &a.state().account_id;
                                let others_remain = before.iter().any(|v| {
                                    v.id != *id
                                        && ![&x, &y].iter().any(
                                            |op| matches!(op, Do::SignOut(gone) if gone == &v.id),
                                        )
                                });
                                if !others_remain
                                    && let Some(login) = before
                                        .iter()
                                        .find(|v| v.id == *id)
                                        .and_then(|v| v.login.as_ref())
                                {
                                    must.remove(login);
                                }
                            }
                            _ => {}
                        }
                    }
                    let (x, y) = (run(x), run(y));
                    x.await.unwrap();
                    y.await.unwrap();
                }
            }
            // The next clicks may come while the keychain is locked, or before **Try again**.
            if roll(2) == 0 && c.locked.swap(false, SeqCst) {
                log.push("unlock".into());
            }
            // It shows only on an account that needs the keychain. The app asks for `main` itself.
            until("the app asks for `main`", || !a.lock().asks_main()).await;
            drop(a.main.lock().await);
            if a.cores().iter().any(|c| c.glance().unread) {
                if c.locked.load(SeqCst) || roll(2) == 0 {
                    continue;
                }
                log.push("Try again".into());
                a.read_again().await;
            }
            c.world.0.lock().unwrap().me_fails = 0;
            for core in a.cores() {
                let g = core.glance();
                if g.signed_in && g.user.is_none() {
                    core.refresh(true).await;
                }
            }
            a.tidy().await;
            // Who is signed in opens their sandbox in Orca, which writes its SSH host.
            for v in a.state().accounts {
                let user = [ALEX, BO, CARA]
                    .into_iter()
                    .find(|u| v.login.as_deref() == Some(login_of(*u)));
                if let (Some(user), AccountStatus::SignedIn) = (user, v.status) {
                    write_host(&c, user);
                    c.with_host.lock().unwrap().insert(user);
                }
            }
            let after = format!("seed {seed}: {}", log.join(", "));
            holds(&c, &a, &after).await;
            let here = a.state().accounts.into_iter().filter_map(|v| v.login);
            let here: HashSet<String> = here.collect();
            assert!(must.is_subset(&here), "{after}: {must:?} not in {here:?}");
            must = here;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_sign_out_and_unnamed_approval_seed_70() {
        anything_goes(70, 30).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn whatever_the_user_does_no_account_is_lost_doubled_or_mixed_up() {
        let seeds = std::env::var("INSTAADE_SEEDS").map_or(4, |s| s.parse().unwrap());
        let runs: Vec<_> = (1..=seeds)
            .map(|seed| tokio::spawn(anything_goes(seed, 30)))
            .collect();
        for r in runs {
            r.await.unwrap();
        }
    }
}
