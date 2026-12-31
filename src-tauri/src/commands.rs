//! The commands the UI calls. Each one parses its arguments and hands off to a `Core` or to
//! `Accounts`.
//! Errors are `ErrorView` values the UI can branch on.
//!
//! A command about a sandbox runs in the account the sandbox belongs to. One about the list of
//! accounts goes to `Accounts`, and `sign_out` and `switch_account` name the account to sign out
//! or to show. One about this computer runs in every account, or in the one that shows. Any other
//! one names the account whose screen it comes from (`account`), since the popover may show
//! another one by the time it runs.
//!
//! An optional `ade` argument picks the ADE (`"t3"`, `"cmux"`, `"orca"`, `"paradev"`,
//! `"paseo"`, `"herdr"`, `"amp"`, `"rex"`). Without it a command uses the sandbox's own ADE (the first in its mark), else
//! the default (T3); `create_sandbox` without it creates a plain sandbox, with no ADE.

use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::accounts::Accounts;
use crate::ade::Ade;
use crate::agents::Agent;
use crate::app::{AppState, CreateArgs, StepsShown, parse_mcp_client, parse_provider};
use crate::errors::ErrorView;
use crate::login;
use crate::old_app;
use crate::repos::RepoView;
use crate::updater::Updater;

type Shared<'a> = State<'a, Arc<Accounts>>;
type Res<T> = Result<T, ErrorView>;

#[tauri::command]
pub fn get_state(accounts: Shared<'_>) -> AppState {
    accounts.state()
}

#[tauri::command]
pub async fn sign_in(accounts: Shared<'_>, account: String, provider: String) -> Res<()> {
    let core = accounts.named(&account)?;
    let Some(p) = parse_provider(&provider) else {
        return core.settle(Err(ErrorView::other("Unknown sign-in provider")));
    };
    core.sign_in(p).await
}

#[tauri::command]
pub async fn sign_out(accounts: Shared<'_>, account: String) -> Res<()> {
    accounts.sign_out(&account).await
}

/// Shows another account of this computer. The one that showed stays signed in and goes on.
#[tauri::command]
pub async fn switch_account(accounts: Shared<'_>, account: String) -> Res<()> {
    accounts.switch(&account).await
}

/// Shows the sign-in of one more account. The others stay as they are.
#[tauri::command]
pub async fn add_account(accounts: Shared<'_>) -> Res<()> {
    accounts.add().await
}

/// Cancel on that sign-in: back to the account that showed before.
#[tauri::command]
pub async fn cancel_add_account(accounts: Shared<'_>) -> Res<()> {
    accounts.cancel_add().await
}

/// Try again on the sign-in, after the keychain did not give the saved one.
#[tauri::command]
pub async fn read_sign_ins(accounts: Shared<'_>) -> Res<()> {
    accounts.read_again().await;
    Ok(())
}

#[tauri::command]
pub fn switch_org(accounts: Shared<'_>, account: String, org_id: String) -> Res<()> {
    accounts.named(&account)?.switch_org(&org_id)
}

#[tauri::command]
#[allow(non_snake_case, clippy::too_many_arguments)]
pub async fn create_sandbox(
    accounts: Shared<'_>,
    account: String,
    name: String,
    snapshot_id: Option<String>,
    vcpus: u32,
    memMiB: u32,
    auto_suspend_after_seconds: Option<i64>,
    ade: Option<Ade>,
) -> Res<()> {
    accounts
        .named(&account)?
        .create_sandbox(CreateArgs {
            name,
            snapshot_id,
            vcpus,
            mem_mib: memMiB,
            auto_suspend_after_seconds,
            ade,
        })
        .await
}

#[tauri::command]
pub async fn connect_sandbox(accounts: Shared<'_>, id: String, ade: Option<Ade>) -> Res<()> {
    accounts.of_sandbox(&id)?.connect_sandbox(&id, ade).await
}

/// Closes a failed create or connect.
#[tauri::command]
pub fn dismiss_progress(accounts: Shared<'_>, account: String) -> Res<()> {
    accounts.named(&account)?.dismiss_progress();
    Ok(())
}

/// The user switched the ADE the sandboxes open in: the errors about the ADE they left go.
#[tauri::command]
pub fn ade_switched(accounts: Shared<'_>, account: String) -> Res<()> {
    accounts.named(&account)?.ade_switched();
    Ok(())
}

/// Looks for the ADEs' desktop apps (T3 Code, cmux, Orca, Paradev, Paseo, and the OpenSSH
/// client for Herdr and Amp) on this computer again, now.
#[tauri::command]
pub async fn refresh_t3(accounts: Shared<'_>) -> Res<()> {
    accounts.refresh_ades().await
}

/// Opens the sandbox in the ADE's app: T3 Code (a connected sandbox is woken, synced and
/// paired again), cmux (its link, with an SSH token), Orca (its SSH host, then the app; what
/// to do next in Orca goes on the sandbox, `AppState::next_steps`), Paradev (the sandbox is
/// woken, then its host opens), Paseo (like Orca, and its address is copied), Herdr (the
/// sandbox is woken, then Herdr Desktop shows it, or without that app a terminal runs Herdr
/// there over SSH) or Amp (the sandbox is woken, then a terminal runs Amp there over SSH). A
/// sandbox without the ADE gets it first.
#[tauri::command]
pub async fn open_in_t3(accounts: Shared<'_>, id: String, ade: Option<Ade>) -> Res<()> {
    accounts.of_sandbox(&id)?.open_in_ade(&id, ade).await
}

/// Opens a terminal ADE (Herdr) on the sandbox in a terminal over SSH, even when its own app
/// (Herdr Desktop) is on this computer.
#[tauri::command]
pub async fn open_ade_in_terminal(accounts: Shared<'_>, id: String, ade: Option<Ade>) -> Res<()> {
    accounts
        .of_sandbox(&id)?
        .open_ade_in_terminal(&id, ade)
        .await
}

/// Done on the next step in the ADE on the sandbox (`AppState::next_steps`). Orca's and
/// Paseo's is saved for the user, so it lasts across restarts.
#[tauri::command]
pub async fn dismiss_next_step(accounts: Shared<'_>, id: String, ade: Ade) -> Res<()> {
    accounts.of_sandbox(&id)?.done_next_step(&id, ade).await
}

/// Hides the popover at Escape, also while a next step holds it.
#[tauri::command]
pub fn hide_popover(app: AppHandle) {
    crate::tray::hide_popover(&app);
}

/// The popover's screen or its switcher's pick changed: the list (`list`) shows every next
/// step, a sandbox's details (`sandbox`) its own, any other screen none, and each only in the
/// ADE the switcher picks (`ade`; None: No ADE) or the one it came in. Only a step it shows
/// holds the popover.
#[tauri::command]
pub fn set_screen(
    accounts: Shared<'_>,
    account: String,
    list: bool,
    sandbox: Option<String>,
    ade: Option<Ade>,
) -> Res<()> {
    let core = accounts.named(&account)?;
    core.set_picked(ade);
    core.set_screen(match (list, sandbox) {
        (true, _) => StepsShown::All,
        (false, Some(id)) => StepsShown::Of(id),
        (false, None) => StepsShown::None,
    });
    Ok(())
}

/// A new pairing link for a connected sandbox, opened in the ADE's app.
#[tauri::command]
pub async fn pair_again(accounts: Shared<'_>, id: String, ade: Option<Ade>) -> Res<()> {
    accounts.of_sandbox(&id)?.pair_again(&id, ade).await
}

#[tauri::command]
pub async fn copy_t3_pairing_link(accounts: Shared<'_>, id: String) -> Res<()> {
    accounts.of_sandbox(&id)?.copy_t3_pairing_link(&id).await
}

/// Copies a new pairing URL of the sandbox's T3 proxy, for T3 Code's Add route (the T3 switch
/// guide). It is cleared from the clipboard a minute later.
#[tauri::command]
pub async fn copy_t3_switch_url(accounts: Shared<'_>, id: String) -> Res<()> {
    accounts.of_sandbox(&id)?.copy_t3_switch_url(&id).await
}

/// Closes the T3 switch guide. `done`: finished or turned off, so it is not offered again for
/// the sandbox.
#[tauri::command]
pub async fn close_t3_switch(accounts: Shared<'_>, id: String, done: bool) -> Res<()> {
    accounts.of_sandbox(&id)?.close_t3_switch(&id, done).await;
    Ok(())
}

#[tauri::command]
pub async fn pause(accounts: Shared<'_>, id: String) -> Res<()> {
    accounts.of_sandbox(&id)?.pause(&id).await
}

#[tauri::command]
pub async fn resume(accounts: Shared<'_>, id: String) -> Res<()> {
    accounts.of_sandbox(&id)?.resume(&id).await
}

#[tauri::command]
pub async fn delete(accounts: Shared<'_>, id: String) -> Res<()> {
    accounts.of_sandbox(&id)?.delete(&id).await
}

#[tauri::command]
#[allow(non_snake_case)]
pub async fn resize(accounts: Shared<'_>, id: String, vcpus: u32, memMiB: u32) -> Res<()> {
    accounts.of_sandbox(&id)?.resize(&id, vcpus, memMiB).await
}

#[tauri::command]
pub async fn set_auto_sleep(accounts: Shared<'_>, id: String, seconds: i64) -> Res<()> {
    accounts.of_sandbox(&id)?.set_auto_sleep(&id, seconds).await
}

/// Sets Amp orbs up in the selected workspace, or repairs them.
#[tauri::command]
pub async fn orbs_set_up(accounts: Shared<'_>, account: String) -> Res<()> {
    accounts.named(&account)?.orbs_set_up().await
}

/// Reads the Amp orbs provider's status into the state.
#[tauri::command]
pub async fn orbs_refresh(accounts: Shared<'_>, account: String) -> Res<()> {
    accounts.named(&account)?.orbs_refresh().await
}

/// Opens the terminal on the provider that signs in to Amp.
#[tauri::command]
pub async fn orbs_sign_in(accounts: Shared<'_>, account: String) -> Res<()> {
    accounts.named(&account)?.orbs_sign_in().await
}

#[tauri::command]
pub async fn orbs_rebuild_image(accounts: Shared<'_>, account: String) -> Res<()> {
    accounts.named(&account)?.orbs_rebuild_image().await
}

#[tauri::command]
pub async fn orbs_remove(accounts: Shared<'_>, account: String) -> Res<()> {
    accounts.named(&account)?.orbs_remove().await
}

/// Sets the ADE (T3) up again on the sandbox. cmux installs nothing there to set up again.
#[tauri::command]
pub async fn reinstall_t3(accounts: Shared<'_>, id: String, ade: Option<Ade>) -> Res<()> {
    accounts.of_sandbox(&id)?.reinstall(&id, ade).await
}

#[tauri::command]
pub async fn agent_sign_in(accounts: Shared<'_>, id: String, agent: Agent) -> Res<()> {
    accounts.of_sandbox(&id)?.agent_sign_in(&id, agent).await
}

/// Whether the agent is signed in on the sandbox. False without any exec when the
/// sandbox is not running.
#[tauri::command]
pub async fn agent_status(accounts: Shared<'_>, id: String, agent: Agent) -> Res<bool> {
    accounts.of_sandbox(&id)?.agent_status(&id, agent).await
}

/// Checks GitHub on the sandbox once, when it runs. The result goes in `state.github`.
#[tauri::command]
pub async fn github_status(accounts: Shared<'_>, id: String) -> Res<()> {
    accounts.of_sandbox(&id)?.github_status(&id).await
}

/// Signs GitHub's CLI in on the sandbox. Resolves when gh is signed in, or when Cancel ends it.
#[tauri::command]
pub async fn github_sign_in(accounts: Shared<'_>, id: String) -> Res<()> {
    accounts.of_sandbox(&id)?.github_sign_in(&id).await
}

#[tauri::command]
pub fn github_cancel(accounts: Shared<'_>, id: String) {
    if let Ok(core) = accounts.of_sandbox(&id) {
        core.github_cancel(&id);
    }
}

/// Opens GitHub's page of the sign-in that waits on the sandbox again.
#[tauri::command]
pub fn github_open_page(accounts: Shared<'_>, id: String) -> Res<()> {
    accounts.of_sandbox(&id)?.github_open_page(&id)
}

/// Done on the block that says GitHub signed in on the sandbox.
#[tauri::command]
pub fn github_done(accounts: Shared<'_>, id: String) {
    if let Ok(core) = accounts.of_sandbox(&id) {
        core.github_done(&id);
    }
}

/// Later on the GitHub sign-in offer of the sandbox: it does not come back, also after a
/// restart.
#[tauri::command]
pub async fn github_later(accounts: Shared<'_>, id: String) -> Res<()> {
    accounts.of_sandbox(&id)?.github_later(&id).await
}

/// The user's GitHub repos on the sandbox, for the repo picker: wakes it and asks gh there once.
#[tauri::command]
pub async fn github_repos(accounts: Shared<'_>, id: String) -> Res<Vec<RepoView>> {
    accounts.of_sandbox(&id)?.github_repos(&id).await
}

/// Clones the GitHub repo on the sandbox with Paradev's CLI, or finds it there, and opens it in
/// Paradev. Resolves when it is done or cancelled: the sandbox's repo step shows how it went.
#[tauri::command]
pub async fn open_repo(accounts: Shared<'_>, id: String, repo: String) -> Res<()> {
    accounts.of_sandbox(&id)?.open_repo(&id, &repo).await
}

/// Cancel on the clone of a repo on the sandbox: kills Paradev's CLI.
#[tauri::command]
pub fn cancel_repo(accounts: Shared<'_>, id: String) {
    if let Ok(core) = accounts.of_sandbox(&id) {
        core.cancel_repo(&id);
    }
}

/// No repo? Open a session, on Paradev's repo step: opens the sandbox's session in Paradev,
/// found or made now. The step stays.
#[tauri::command]
pub async fn open_session(accounts: Shared<'_>, id: String) -> Res<()> {
    accounts.of_sandbox(&id)?.open_session(&id).await
}

#[tauri::command]
pub async fn ssh_command(accounts: Shared<'_>, id: String) -> Res<String> {
    accounts.of_sandbox(&id)?.ssh_command(&id).await
}

#[tauri::command]
pub async fn open_ssh(accounts: Shared<'_>, id: String) -> Res<()> {
    accounts.of_sandbox(&id)?.open_ssh(&id).await
}

#[tauri::command]
pub async fn add_mcp(accounts: Shared<'_>, account: String, client: String) -> Res<()> {
    let Some(c) = parse_mcp_client(&client) else {
        return accounts
            .named(&account)?
            .settle(Err(ErrorView::other("Unknown client")));
    };
    accounts.add_mcp(&account, c).await
}

#[tauri::command]
pub fn set_start_at_login(app: AppHandle, accounts: Shared<'_>, on: bool) -> Res<()> {
    let core = accounts.shown();
    if on {
        match login::enable(&app) {
            login::TurnOn::On => {}
            // macOS 13 and later: the person declined the app's login item before. Only they
            // can allow it again, in System Settings.
            login::TurnOn::Approval => {
                login::open_login_items();
                accounts.each(|c| c.set_start_at_login(false));
                return core.settle(Err(ErrorView::other(format!(
                    "Allow {} in System Settings, under Login Items.",
                    app.package_info().name
                ))));
            }
            login::TurnOn::Failed(e) => return core.settle(Err(ErrorView::other(e))),
        }
    } else if let Err(e) = login::disable(&app) {
        return core.settle(Err(ErrorView::other(e)));
    }
    accounts.each(|c| c.set_start_at_login(on));
    core.settle(Ok(()))
}

/// Move to Trash on the notice about the old app. When the app starts at login, its login item
/// may still name the old copy. So it is turned off while that copy is there to be recognized
/// (a LaunchAgent counts as ours by its bundle), and on again after the move, for this app,
/// whatever the move came to.
#[tauri::command]
pub fn trash_old_app(app: AppHandle, accounts: Shared<'_>) -> Res<()> {
    let core = accounts.shown();
    let Some(old) = core.state().old_app else {
        return core.settle(Ok(()));
    };
    let on = login::is_enabled(&app);
    if on {
        // When this fails, turning it on again below still says how it ended.
        let _ = login::disable(&app);
    }
    let moved = old_app::trash_offered(&old, &app.config().identifier);
    let again = if on { login_again(&app) } else { Ok(()) };
    let on = login::is_enabled(&app);
    accounts.each(|c| c.set_start_at_login(on));
    if moved.is_ok() {
        accounts.each(|c| c.set_old_app(None));
    }
    core.settle(moved.map_err(ErrorView::other).and(again))
}

/// Turns start at login on again after Move to Trash, so the login item names this app.
fn login_again(app: &AppHandle) -> Res<()> {
    let name = &app.package_info().name;
    match login::enable(app) {
        login::TurnOn::On => Ok(()),
        login::TurnOn::Approval => Err(ErrorView::other(format!(
            "To start {name} at login again, allow it in System Settings, under Login Items."
        ))),
        login::TurnOn::Failed(e) => Err(ErrorView::other(format!(
            "{name} could not start at login again: {e}. Turn it on in Settings."
        ))),
    }
}

/// Not now on the notice about the old app: it is not offered again until the next launch.
#[tauri::command]
pub fn dismiss_old_app(accounts: Shared<'_>) {
    accounts.each(|c| c.set_old_app(None));
}

#[tauri::command]
pub fn open_url(accounts: Shared<'_>, url: String) -> Res<()> {
    accounts.shown().open_url(&url)
}

/// Check for updates: reads the update manifest now and shows what it found in
/// `state.update`. Never downloads. Async, like `install_update`, so it never runs on the main
/// thread (see `Updater`).
#[tauri::command]
pub async fn check_for_updates(updater: State<'_, Arc<Updater>>) -> Res<()> {
    updater.check_now().await
}

/// Update: downloads the update on offer, checks its signature, installs it and restarts the
/// app. A failure shows in `state.update`, with Retry.
#[tauri::command]
pub async fn install_update(updater: State<'_, Arc<Updater>>) -> Res<()> {
    updater.inner().clone().install().await
}
