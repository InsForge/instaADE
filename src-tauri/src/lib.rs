pub mod accounts;
pub mod ade;
pub mod agents;
pub mod api;
pub mod app;
pub mod auth;
pub mod clipboard;
pub mod commands;
pub mod connected;
pub mod errors;
pub mod gate;
pub mod github;
pub mod login;
pub mod mcp;
pub mod old_app;
pub mod orbs;
pub mod process;
pub mod repos;
pub mod sandbox;
pub mod settings;
pub mod ssh;
pub mod ssh_config;
pub mod t3proxy;
pub mod tray;
pub mod updater;

use std::sync::{Arc, OnceLock};

use tauri::{Emitter, Manager, WindowEvent};
#[cfg(target_os = "macos")]
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_opener::OpenerExt;

use crate::accounts::{Accounts, Parts, Seat};
use crate::app::{AppState, Core, Opener, api_base};
use crate::auth::KeyringStore;
use crate::clipboard::SecretClipboard;
use crate::connected::FileConnectedStore;
use crate::mcp::KeyringKeyStore;
use crate::settings::FileSettings;
use crate::ssh::KeyringSshStore;
use crate::updater::{PluginSource, UpdateView, Updater};

/// InstaBox's bundle identifier. Instabox Preview has its own.
pub(crate) const APP_IDENTIFIER: &str = "sh.instabox.bridge";
/// The keychain service before startup sets one: Instabox's identifier.
const DEFAULT_KEYCHAIN_SERVICE: &str = APP_IDENTIFIER;
static KEYCHAIN_SERVICE: OnceLock<String> = OnceLock::new();

/// The keychain service that holds the app's secrets: the identifier the app was bundled
/// with, set at startup. InstaADE Preview has its own identifier, so it never shares a
/// sign-in with InstaADE.
pub(crate) fn keychain_service() -> &'static str {
    service_or_default(KEYCHAIN_SERVICE.get())
}

fn service_or_default(set: Option<&'static String>) -> &'static str {
    set.map_or(DEFAULT_KEYCHAIN_SERVICE, String::as_str)
}

pub fn run() {
    let context = tauri::generate_context!();
    // Before the single-instance plugin, which hands this launch to a running copy and exits:
    // a running old copy (Instabox.app) is asked to quit first, so this app takes over.
    old_app::quit_running(&context.config().identifier, !cfg!(debug_assertions));
    let builder = tauri::Builder::default()
        // Single instance first: a second launch opens the running popover.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_popover(app, None);
        }))
        .plugin(tauri_plugin_opener::init())
        // Only Rust uses it (`updater`): the popover gets no updater permissions.
        .plugin(tauri_plugin_updater::Builder::new().build());
    // The login item before macOS 13. `login` uses SMAppService instead on macOS 13 and later,
    // and on Windows the current user's Run entry.
    #[cfg(not(windows))]
    let builder = builder.plugin(autostart(&context.config().identifier));
    let app = builder
        .manage(tray::TrayMemo::default())
        .manage(tray::HiddenAt::default())
        .setup(|app| {
            // First, while the Apple event that launched the app is still current.
            let at_login = login::launched_at_login();
            // Before anything reads the keychain.
            let _ = KEYCHAIN_SERVICE.set(app.config().identifier.clone());
            let handle = app.handle().clone();
            // A menu-bar app: no Dock icon.
            #[cfg(target_os = "macos")]
            let _ = handle.set_activation_policy(tauri::ActivationPolicy::Accessory);
            // With an app, the opener runs `open -a <app> -- <url>` on macOS: only that app
            // gets the URL, whatever else handles its scheme. It runs it itself
            // (`process::open_in_app`), so a failure says why and never holds the URL.
            let opener: Opener = {
                let h = handle.clone();
                Arc::new(move |url: &str, app: Option<&std::path::Path>| {
                    #[cfg(target_os = "macos")]
                    if let Some(app) = app {
                        return process::open_in_app(url, app);
                    }
                    h.opener()
                        .open_url(url, app.map(|p| p.to_string_lossy().into_owned()))
                        .map_err(|e| e.to_string())
                })
            };
            let publish = {
                let h = handle.clone();
                Arc::new(move |state: &AppState| {
                    let _ = h.emit("state", state);
                    tray::update(&h, state);
                })
            };
            let config_dir = handle.path().app_config_dir().unwrap_or_default();
            let visible = {
                let h = handle.clone();
                Arc::new(move || {
                    h.get_webview_window(tray::MAIN_WINDOW)
                        .and_then(|w| w.is_visible().ok())
                        .unwrap_or(false)
                })
            };
            // The T3 local proxy: on unless INSTAADE_T3_PROXY turns it off. One serves the
            // sandboxes of every account, so it is made after them and given to each.
            let gate = t3proxy::Gate::from_env();
            let t3_proxy_dir = config_dir.join("t3-proxy");
            let base = api_base(std::env::var("INSTABOX_API_URL").ok());
            // A core for each instabox account of this computer. Each has its own keychain
            // entries. The files name the user in what they keep, and are one for all of them.
            let shared_hub: Arc<OnceLock<Arc<t3proxy::Hub>>> = Arc::default();
            let build = {
                let (h, hub) = (handle.clone(), shared_hub.clone());
                let connected =
                    Arc::new(FileConnectedStore::new(config_dir.join("connected.json")));
                // Later on the GitHub sign-in of a sandbox, and Done on Orca's and Paseo's next
                // step, last across restarts.
                let settings = Arc::new(FileSettings::new(config_dir.join("settings.json")));
                let clipboard = Arc::new(SecretClipboard::system());
                let (base, visible) = (base.clone(), visible.clone());
                let t3_proxy_dir = t3_proxy_dir.clone();
                Arc::new(move |seat: Seat| {
                    let core = Core::new(
                        base.clone(),
                        Arc::new(KeyringKeyStore::of(&seat.id)),
                        // Each flow wraps it so a new background token also rewrites the
                        // sandbox's SSH host (Orca, Paseo) of the flow's account only
                        // (`Core::token_store`). A sign-out removes the hosts of its account
                        // (`Accounts::settle_hosts`).
                        Arc::new(KeyringSshStore::of(&seat.id)),
                        connected.clone(),
                        opener.clone(),
                        seat.emit,
                        dirs::home_dir().unwrap_or_default(),
                    )
                    .with_clipboard(clipboard.clone());
                    core.set_settings(settings.clone());
                    core.set_t3_proxy_dir(t3_proxy_dir.clone());
                    if let Some(hub) = hub.get() {
                        core.set_t3_proxy(hub.clone(), gate);
                    }
                    // A connect's next step shows a hidden popover, without the focus. One of an
                    // account the popover does not show waits on its sandbox there.
                    core.set_show_popover({
                        let (h, shown) = (h.clone(), seat.shown.clone());
                        Arc::new(move || {
                            if shown() {
                                let app = h.clone();
                                let _ = h.run_on_main_thread(move || tray::reveal_popover(&app));
                            }
                        })
                    });
                    core.set_popover_shown({
                        let (visible, shown) = (visible.clone(), seat.shown);
                        Arc::new(move || shown() && visible())
                    });
                    core
                })
            };
            let accounts = Accounts::new(Parts {
                base,
                file: config_dir.join("accounts.json"),
                build,
                tokens: Arc::new(|id: &str| Arc::new(KeyringStore::of(id))),
                publish,
                visible,
                api_key: std::env::var("INSTABOX_API_KEY").is_ok_and(|k| !k.is_empty()),
            });
            let release = !cfg!(debug_assertions);
            // On macOS 13 and later, a LaunchAgent an older build wrote becomes the app's own
            // login item.
            login::migrate(&handle, release);
            // macOS: a copy of the app from before it was InstaADE is offered for the Trash.
            let old = old_app::look(&app.config().identifier, release);
            accounts.each(|c| c.set_old_app(old.clone()));
            // Without a config dir there is nowhere to save the marker, so no default.
            let marker = handle
                .path()
                .app_config_dir()
                .ok()
                .map(|d| d.join(login::DEFAULT_MARKER));
            let marked = marker.as_ref().is_none_or(|m| m.exists());
            let enabled = login::is_enabled(&handle);
            match login::startup(release, marked, enabled) {
                login::Startup::Keep => {}
                login::Startup::Rewrite => {
                    if let Err(e) = login::rewrite(&handle) {
                        eprintln!("start at login: could not update the login item: {e}");
                    }
                }
                login::Startup::TurnOn => {
                    // Marked only once the item is on, so a failed attempt is tried again next
                    // launch. A person who declined the app's login item before (macOS 13 and
                    // later) keeps that choice: marked too, and System Settings stays closed.
                    // A default that cannot be marked is undone, so it never turns the item
                    // back on after the person turned it off.
                    if let Some(m) = marker.as_deref() {
                        match login::enable(&handle) {
                            login::TurnOn::On | login::TurnOn::Approval => {
                                if let Err(e) = login::mark(m) {
                                    eprintln!("start at login: could not save the default: {e}");
                                    let _ = login::disable(&handle);
                                }
                            }
                            login::TurnOn::Failed(e) => {
                                eprintln!("start at login: could not turn it on: {e}")
                            }
                        }
                    }
                }
            }
            let at_login_on = login::is_enabled(&handle);
            accounts.each(|c| c.set_start_at_login(at_login_on));
            if gate.on() {
                let hub = t3proxy::Hub::new(
                    t3_proxy_dir,
                    Arc::new(t3proxy::hub::Instabox::new(accounts.for_proxies())),
                    Arc::new(t3proxy::hub::KeyringTokenStore),
                    t3proxy::runtime::Tuning::default(),
                    // A T3 without DPoP gets a bearer session only with INSTAADE_T3_PROXY=any.
                    gate == t3proxy::Gate::Any,
                );
                // For the accounts added later, and for those already here.
                let _ = shared_hub.set(hub.clone());
                accounts.each(|c| c.set_t3_proxy(hub.clone(), gate));
                tauri::async_runtime::spawn(async move { hub.start_saved().await });
            }
            app.manage(accounts.clone());
            let updates = Arc::new(Updater::new(
                handle.package_info().version.clone(),
                updater::enabled(&app.config().identifier, release),
                Arc::new(PluginSource::new(handle.clone(), {
                    let a = accounts.clone();
                    Arc::new(move || a.shown().on_quit())
                })),
                {
                    let a = accounts.clone();
                    Arc::new(move |u: UpdateView| a.each(|c| c.set_update(Some(u.clone()))))
                },
                // Through the app's exit, so `on_quit` runs before the new version starts.
                {
                    let h = handle.clone();
                    Arc::new(move || h.request_restart())
                },
            ));
            updates.publish();
            app.manage(updates.clone());
            tauri::async_runtime::spawn(updates.run());
            tray::build(&handle, accounts.clone())?;
            // Opened by hand: show where the app lives. Started at login: stay in the menu bar.
            if !at_login {
                let h = handle.clone();
                tauri::async_runtime::spawn(async move {
                    // Give the menu bar time to lay out the icon.
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    tray::show_popover(&h, None);
                });
            }

            tauri::async_runtime::spawn(async move { accounts.start().await });
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Closing the popover keeps the app in the menu bar.
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                tray::release(window.app_handle());
                let _ = window.hide();
            }
            WindowEvent::Focused(false) => tray::hide_on_blur(window),
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::sign_in,
            commands::sign_out,
            commands::switch_account,
            commands::add_account,
            commands::cancel_add_account,
            commands::read_sign_ins,
            commands::switch_org,
            commands::create_sandbox,
            commands::connect_sandbox,
            commands::dismiss_progress,
            commands::ade_switched,
            commands::refresh_t3,
            commands::open_in_t3,
            commands::open_ade_in_terminal,
            commands::pair_again,
            commands::copy_t3_pairing_link,
            commands::copy_t3_switch_url,
            commands::close_t3_switch,
            commands::dismiss_next_step,
            commands::hide_popover,
            commands::set_screen,
            commands::pause,
            commands::resume,
            commands::delete,
            commands::resize,
            commands::set_auto_sleep,
            commands::orbs_set_up,
            commands::orbs_refresh,
            commands::orbs_sign_in,
            commands::orbs_rebuild_image,
            commands::orbs_remove,
            commands::reinstall_t3,
            commands::agent_sign_in,
            commands::agent_status,
            commands::github_status,
            commands::github_sign_in,
            commands::github_cancel,
            commands::github_open_page,
            commands::github_done,
            commands::github_later,
            commands::github_repos,
            commands::open_repo,
            commands::cancel_repo,
            commands::open_session,
            commands::ssh_command,
            commands::open_ssh,
            commands::add_mcp,
            commands::set_start_at_login,
            commands::trash_old_app,
            commands::dismiss_old_app,
            commands::open_url,
            commands::check_for_updates,
            commands::install_update,
        ])
        .build(context)
        .expect("error while building InstaADE");

    app.run(|app, event| {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = event {
            tray::show_popover(app, None);
        }
        // A copied SSH address whose minute is not up yet does not outlive the app, nor an
        // update's restart.
        if let tauri::RunEvent::Exit = event
            && let Some(accounts) = app.try_state::<Arc<Accounts>>()
        {
            // The accounts share one clipboard.
            accounts.shown().on_quit();
        }
    });
}

/// The autostart plugin: the login item before macOS 13. On macOS its LaunchAgent keeps the
/// label older releases gave it (see `login::agent_label`).
#[cfg(not(windows))]
fn autostart<R: tauri::Runtime>(identifier: &str) -> tauri::plugin::TauriPlugin<R> {
    let builder = tauri_plugin_autostart::Builder::new().args([login::AT_LOGIN]);
    #[cfg(target_os = "macos")]
    let builder = builder
        .macos_launcher(MacosLauncher::LaunchAgent)
        .app_name(login::agent_label(identifier));
    #[cfg(not(target_os = "macos"))]
    let _ = identifier;
    builder.build()
}

/// Runs `f`, a call to the OS keychain. On Linux the keyring may ask for its password first, and
/// the call lasts until the user answers. Each account of this computer can wait there at the
/// same time, and they could be as many as the threads of the async runtime: this gives it
/// another thread meanwhile, so the rest of the app goes on.
///
/// There, one call at a time: GNOME's keyring asks once, and when the user cancels that, a call
/// that waited behind it never ends. On macOS each entry has a question of its own, and the
/// sign-in or the SSH tokens of an account do not wait for the question of another account.
pub(crate) fn in_keychain<R>(f: impl FnOnce() -> R) -> R {
    use tokio::runtime::{Handle, RuntimeFlavor};
    let f = || {
        #[cfg(target_os = "linux")]
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        #[cfg(target_os = "linux")]
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        f()
    };
    match Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(RuntimeFlavor::MultiThread) => tokio::task::block_in_place(f),
        _ => f(),
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_KEYCHAIN_SERVICE, in_keychain, service_or_default};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn the_app_goes_on_while_every_account_waits_for_the_keychain() {
        const SOON: Duration = Duration::from_secs(10);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .build()
            .unwrap();
        // As many accounts as threads, and nobody types the password.
        let (asks, asked) = channel();
        let answers: Vec<_> = (0..2)
            .map(|_| {
                let (answer, answered) = channel::<()>();
                let asks = asks.clone();
                rt.spawn(async move {
                    asks.send(()).unwrap();
                    in_keychain(|| {
                        let _ = answered.recv();
                    });
                });
                answer
            })
            .collect();
        for _ in 0..2 {
            asked.recv_timeout(SOON).unwrap();
        }
        let (done, goes_on) = channel();
        rt.spawn(async move { done.send(()).unwrap() });
        let goes_on = goes_on.recv_timeout(SOON);
        drop(answers);
        assert_eq!(goes_on, Ok(()));
        // Outside the runtime it is a plain call.
        assert_eq!(in_keychain(|| 7), 7);
    }

    fn identifier(conf: &str) -> String {
        let v: serde_json::Value = serde_json::from_str(conf).unwrap();
        v["identifier"].as_str().unwrap().to_string()
    }

    #[test]
    fn the_keychain_service_is_the_bundle_identifier() {
        let app = identifier(include_str!("../tauri.conf.json"));
        let preview = identifier(include_str!("../tauri.preview.conf.json"));
        assert_ne!(app, preview, "a preview installs next to InstaADE");
        let preview_conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.preview.conf.json")).unwrap();
        assert_ne!(
            preview_conf["mainBinaryName"].as_str(),
            Some("instabox-bridge"),
            "preview binary name must not collide with release /usr/bin/instabox-bridge"
        );
        assert!(
            preview_conf["mainBinaryName"]
                .as_str()
                .is_some_and(|n| !n.is_empty()),
            "preview sets its own binary name"
        );
        // Before startup sets it, the service is InstaADE's identifier.
        assert_eq!(service_or_default(None), app);
        assert_eq!(DEFAULT_KEYCHAIN_SERVICE, app);
        // InstaADE Preview sets its own identifier, so its secrets live apart.
        let set: &'static String = Box::leak(Box::new(preview.clone()));
        assert_eq!(service_or_default(Some(set)), preview);
    }
}
