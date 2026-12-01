//! Start at login. A release build turns it on at its first launch, once. After that the
//! person's choice stands. A debug build never touches the login item by itself, so
//! `bun tauri dev` never makes a dev binary start at login.
//!
//! On macOS 13 and later the login item is the app itself, registered through SMAppService
//! (`mainApp`). A LaunchAgent an older build wrote moves to it at startup. Older macOS keeps
//! the autostart plugin's item, a LaunchAgent. On Windows it is the current user's Run
//! registry entry, also when the app runs as administrator (see the `windows` module).

use std::path::Path;

use tauri::{AppHandle, Runtime};
#[cfg(not(windows))]
use tauri_plugin_autostart::ManagerExt as _;

/// The file in the app config dir that says the default was applied.
pub const DEFAULT_MARKER: &str = "start-at-login-default";

/// The argument the autostart plugin's item passes, so a start at login does not open the
/// popover. SMAppService cannot pass arguments: see [`at_login`].
pub const AT_LOGIN: &str = "--at-login";

/// The label of the autostart plugin's LaunchAgent on macOS, which is also its file name. It
/// is the app's name from before InstaADE, so the LaunchAgent older releases wrote carries
/// over: before macOS 13 the app keeps it, and from 13 on it moves to SMAppService.
pub fn agent_label(identifier: &str) -> &'static str {
    if identifier.ends_with(".preview") {
        "Instabox Preview"
    } else {
        "Instabox"
    }
}

// Four-character codes from the Apple event headers: AppleEvents.h and AERegistry.h.
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt"); // kCoreEventClass
const OPEN_APPLICATION: u32 = u32::from_be_bytes(*b"oapp"); // kAEOpenApplication
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const PROP_DATA: u32 = u32::from_be_bytes(*b"prdt"); // keyAEPropData
const LAUNCHED_AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit"); // keyAELaunchedAsLogInItem

/// What startup does with the login item.
#[derive(Debug, PartialEq, Eq)]
pub enum Startup {
    /// Leave it as it is.
    Keep,
    /// Write it again, so one an older build made gets `--at-login`. Only the autostart
    /// plugin's item has arguments; [`rewrite`] leaves the SMAppService item alone.
    Rewrite,
    /// The first launch of a release build: save the marker, then turn it on.
    TurnOn,
}

/// `release`: this is a release build. `marked`: the default was applied before.
/// `enabled`: the login item is on now.
pub fn startup(release: bool, marked: bool, enabled: bool) -> Startup {
    match (release, marked, enabled) {
        (false, _, _) => Startup::Keep,
        (true, false, _) => Startup::TurnOn,
        (true, true, true) => Startup::Rewrite,
        (true, true, false) => Startup::Keep,
    }
}

/// The Apple event that launched the app on macOS.
#[derive(Debug, Clone, Copy)]
pub struct LaunchEvent {
    pub class: u32,
    pub id: u32,
    /// The enum code of its `keyAEPropData` parameter, when it has one.
    pub prop: Option<u32>,
}

/// Whether this launch is a start at login. `flag`: the arguments hold [`AT_LOGIN`], which
/// the autostart plugin's item passes. `event`: the Apple event that launched the app. macOS
/// marks the open-application event of a login item with `keyAELaunchedAsLogInItem`
/// (AERegistry.h). A launch by hand (Finder, Spotlight, `open`) sends it without the mark.
pub fn at_login(flag: bool, event: Option<LaunchEvent>) -> bool {
    flag || event.is_some_and(|e| {
        e.class == CORE_EVENT_CLASS
            && e.id == OPEN_APPLICATION
            && e.prop == Some(LAUNCHED_AS_LOGIN_ITEM)
    })
}

/// A LaunchAgent an older build wrote, as macOS 13 and later sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Legacy {
    /// There is none, or the file is not this app's.
    None,
    /// It is there and macOS runs it at login.
    On,
    /// It is there, but the person turned it off in System Settings.
    Off,
}

/// What startup does with a legacy LaunchAgent.
#[derive(Debug, PartialEq, Eq)]
pub enum Migration {
    /// Leave everything as it is.
    Nothing,
    /// Register the app as its own login item. Remove the LaunchAgent only once that worked.
    Register,
    /// Remove the LaunchAgent and register nothing.
    Remove,
}

/// `release`: this is a release build. `registered`: the app is its own login item and on.
/// A debug build moves nothing, as it never touches the login item by itself.
pub fn migration(release: bool, legacy: Legacy, registered: bool) -> Migration {
    match (release, legacy, registered) {
        (false, _, _) | (true, Legacy::None, _) => Migration::Nothing,
        (true, Legacy::On, false) => Migration::Register,
        // Already moved, or the person turned it off: keep their choice.
        (true, Legacy::On, true) | (true, Legacy::Off, _) => Migration::Remove,
    }
}

/// Whether unloading the LaunchAgent's job is safe. Unloading a job stops its process, so not
/// when launchd started this very process from it: then it passed `--at-login` (`flag`), and
/// launchd sets `XPC_SERVICE_NAME` to the job's label. The job then ends at logout.
pub fn may_unload(flag: bool, xpc_service_name: Option<&str>, label: &str) -> bool {
    !flag && xpc_service_name != Some(label)
}

// SMAppService error codes, from the enum at SMErrors.h:58-70 in the macOS SDK, which starts
// at kSMErrorInternalFailure = 2. LaunchDeniedByUser: "The user declined to allow the job to
// launch".
const ERROR_LAUNCH_DENIED_BY_USER: isize = 11; // kSMErrorLaunchDeniedByUser, SMErrors.h:68
const ERROR_ALREADY_REGISTERED: isize = 12; // kSMErrorAlreadyRegistered, SMErrors.h:69

/// An error from SMAppService: its code and message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceError {
    pub code: isize,
    pub message: String,
}

/// What turning start at login on came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOn {
    /// It is on.
    On,
    /// The person declined the app's login item before. Only they can allow it again, in
    /// Login Items in System Settings.
    Approval,
    /// It failed with this message.
    Failed(String),
}

/// Turns the SMAppService item on. `needs_approval`: the status is RequiresApproval.
/// `register`: registers the app. Registering is not tried while macOS waits for the
/// person's approval, and kSMErrorLaunchDeniedByUser means the same thing.
pub fn turn_on(
    needs_approval: impl Fn() -> bool,
    register: impl FnOnce() -> Result<(), ServiceError>,
) -> TurnOn {
    if needs_approval() {
        return TurnOn::Approval;
    }
    match register() {
        Ok(()) => {}
        Err(e) if e.code == ERROR_ALREADY_REGISTERED => {}
        Err(e) if e.code == ERROR_LAUNCH_DENIED_BY_USER => return TurnOn::Approval,
        Err(e) => return TurnOn::Failed(e.message),
    }
    // Registered, but macOS may still wait for the person.
    if needs_approval() {
        TurnOn::Approval
    } else {
        TurnOn::On
    }
}

/// Whether the migration removes the LaunchAgent after trying to register the app. Not when
/// registering failed: the LaunchAgent still starts the app, and the next launch tries again.
/// When the person declined the app's login item, they turned start at login off, as for
/// [`Legacy::Off`].
pub fn removes_legacy(outcome: &TurnOn) -> bool {
    !matches!(outcome, TurnOn::Failed(_))
}

/// Whether the arguments hold [`AT_LOGIN`].
fn has_flag() -> bool {
    std::env::args().any(|a| a == AT_LOGIN)
}

/// Whether this launch is a start at login. Call it first in setup: on macOS the launch's
/// Apple event is current only during `applicationDidFinishLaunching`, which runs setup.
pub fn launched_at_login() -> bool {
    #[cfg(target_os = "macos")]
    let event = macos::launch_event();
    #[cfg(not(target_os = "macos"))]
    let event = None;
    at_login(has_flag(), event)
}

/// Whether the app starts at login now.
pub fn is_enabled<R: Runtime>(app: &AppHandle<R>) -> bool {
    #[cfg(target_os = "macos")]
    if let Some(item) = macos::Item::new(app) {
        return item.is_enabled();
    }
    #[cfg(windows)]
    {
        windows::Item::new(app).is_ok_and(|item| item.is_enabled())
    }
    #[cfg(not(windows))]
    {
        app.autolaunch().is_enabled().unwrap_or(false)
    }
}

/// Turns start at login on. Only the SMAppService item can come to [`TurnOn::Approval`].
pub fn enable<R: Runtime>(app: &AppHandle<R>) -> TurnOn {
    #[cfg(target_os = "macos")]
    if let Some(item) = macos::Item::new(app) {
        return item.enable();
    }
    #[cfg(windows)]
    let r = windows::Item::new(app).and_then(|item| item.enable());
    #[cfg(not(windows))]
    let r = app.autolaunch().enable().map_err(|e| e.to_string());
    match r {
        Ok(()) => TurnOn::On,
        Err(e) => TurnOn::Failed(e),
    }
}

/// Turns start at login off.
pub fn disable<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if let Some(item) = macos::Item::new(app) {
        return item.disable();
    }
    #[cfg(windows)]
    {
        windows::Item::new(app).and_then(|item| item.disable())
    }
    #[cfg(not(windows))]
    {
        app.autolaunch().disable().map_err(|e| e.to_string())
    }
}

/// Writes the autostart plugin's item, or the Windows Run entry, again. The SMAppService item
/// has nothing to rewrite.
pub fn rewrite<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if macos::Item::new(app).is_some() {
        return Ok(());
    }
    match enable(app) {
        TurnOn::Failed(e) => Err(e),
        TurnOn::On | TurnOn::Approval => Ok(()),
    }
}

/// Opens Login Items in System Settings, on macOS 13 and later.
pub fn open_login_items() {
    #[cfg(target_os = "macos")]
    macos::open_login_items();
}

/// Moves a LaunchAgent an older build wrote to the SMAppService item, keeping it on or off
/// as the person had it. Runs on every launch of macOS 13 and later; once the LaunchAgent is
/// gone there is nothing left to do.
pub fn migrate<R: Runtime>(app: &AppHandle<R>, release: bool) {
    #[cfg(target_os = "macos")]
    if let Some(item) = macos::Item::new(app) {
        item.migrate(release);
    }
    let _ = (app, release);
}

/// Saves the marker at `path`, with its folder.
pub fn mark(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, "")
}

/// Whether the Windows Run entry `value` starts `exe`, with its path in quotes or without.
#[cfg_attr(not(windows), allow(dead_code))]
fn runs(value: &str, exe: &str) -> bool {
    let rest = value
        .strip_prefix(&format!("\"{exe}\""))
        .or_else(|| value.strip_prefix(exe));
    // The path must end where the arguments begin: `<exe>.bak` is another program.
    rest.is_some_and(|r| r.is_empty() || r.starts_with(char::is_whitespace))
}

/// Start at login on Windows: a value named after the app in the current user's Run key,
/// `"<exe>" --at-login`. The autostart plugin lets auto-launch pick the key, and run as
/// administrator it picks the machine's, which starts the app for every user of the computer,
/// and leaves the path without quotes, so a path with a space in it (a user name such as
/// "Jane Doe") may not start. So this writes the current user's key itself, and touches the
/// machine's key only to remove the entry of this program that an older build wrote there.
#[cfg(windows)]
mod windows {
    use tauri::{AppHandle, Runtime};
    use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE};

    use super::{AT_LOGIN, runs};

    pub const RUN: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
    /// Where Task Manager keeps whether each Run entry is on, in the root of the entry.
    pub const APPROVED: &str =
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    /// ERROR_FILE_NOT_FOUND as an HRESULT: no such key or value.
    const NOT_FOUND: i32 = 0x8007_0002_u32 as i32;

    pub struct Item {
        /// The value's name: the app's product name.
        name: String,
        /// This process's executable.
        exe: String,
    }

    impl Item {
        pub fn new<R: Runtime>(app: &AppHandle<R>) -> Result<Self, String> {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            Ok(Self::with(
                &app.package_info().name,
                &exe.display().to_string(),
            ))
        }

        pub fn with(name: &str, exe: &str) -> Self {
            Self {
                name: name.to_string(),
                exe: exe.to_string(),
            }
        }

        /// Whether an entry starts the app at login: the current user's, or this program's
        /// in the machine's key, each on in Task Manager of its own root.
        pub fn is_enabled(&self) -> bool {
            let user = CURRENT_USER
                .open(RUN)
                .and_then(|key| key.get_string(&self.name))
                .is_ok();
            (user && approved(CURRENT_USER, &self.name))
                || (self.machine_entry() && approved(LOCAL_MACHINE, &self.name))
        }

        /// Writes the entry, on in Task Manager. Run as administrator, it also removes this
        /// program's entry from the machine's key, where an older build run as administrator
        /// wrote it.
        pub fn enable(&self) -> Result<(), String> {
            let command = format!("\"{}\" {AT_LOGIN}", self.exe);
            CURRENT_USER
                .create(RUN)
                .and_then(|key| key.set_string(&self.name, command))
                .and_then(|()| remove(CURRENT_USER, APPROVED, &self.name))
                .map_err(|e| e.to_string())?;
            if self.machine_entry()
                && let Err(e) = self.remove_machine_entry()
            {
                // Not as administrator. Both entries start the app, and the single-instance
                // plugin hands the second launch to the first.
                eprintln!("start at login: could not remove the machine's Run entry: {e}");
            }
            Ok(())
        }

        /// Removes the entry, and this program's in the machine's key, which only an
        /// administrator can.
        pub fn disable(&self) -> Result<(), String> {
            remove(CURRENT_USER, RUN, &self.name).map_err(|e| e.to_string())?;
            if self.machine_entry() && self.remove_machine_entry().is_err() {
                let name = &self.name;
                return Err(format!(
                    "An older {name} run as administrator set it to start at login for every \
                     user. Run {name} as administrator to turn it off."
                ));
            }
            Ok(())
        }

        /// Whether the machine's key has an entry by this name that starts this program.
        fn machine_entry(&self) -> bool {
            LOCAL_MACHINE
                .open(RUN)
                .and_then(|key| key.get_string(&self.name))
                .is_ok_and(|value| runs(&value, &self.exe))
        }

        /// Removes this program's entry from the machine's key, with its Task Manager state.
        fn remove_machine_entry(&self) -> windows_registry::Result<()> {
            remove(LOCAL_MACHINE, RUN, &self.name)?;
            remove(LOCAL_MACHINE, APPROVED, &self.name)
        }
    }

    /// Whether Task Manager has the entry `name` of `root` on: its value is not there, or ends
    /// in 8 zero bytes. Turning it off writes the time there.
    fn approved(root: &Key, name: &str) -> bool {
        match root.open(APPROVED).and_then(|key| key.get_value(name)) {
            Ok(value) => value.len() < 8 || value.iter().rev().take(8).all(|b| *b == 0),
            Err(_) => true,
        }
    }

    /// Removes the value `name` under `path`. One that is not there is fine.
    fn remove(root: &Key, path: &str, name: &str) -> windows_registry::Result<()> {
        match root
            .options()
            .write()
            .open(path)
            .and_then(|key| key.remove_value(name))
        {
            Err(e) if e.code().0 == NOT_FOUND => Ok(()),
            r => r,
        }
    }

    /// These write values with a name of their own in the Run keys, and remove them.
    #[cfg(test)]
    mod tests {
        use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE, Type};

        use super::{APPROVED, Item, RUN};

        /// A path with a space in it. Nothing reads it, so it need not exist.
        const EXE: &str = r"C:\Users\Jane Doe\AppData\Local\InstaADE\instabox-bridge.exe";

        /// A value name only one test uses. Dropping it removes the test's values from both
        /// keys and from Task Manager's, whatever the test came to.
        struct Entry(String);

        impl Entry {
            fn new() -> Self {
                Self(format!("InstaADE test {}", uuid::Uuid::new_v4()))
            }
        }

        impl Drop for Entry {
            fn drop(&mut self) {
                for root in [CURRENT_USER, LOCAL_MACHINE] {
                    for path in [RUN, APPROVED] {
                        let _ = root
                            .options()
                            .write()
                            .open(path)
                            .and_then(|key| key.remove_value(&self.0));
                    }
                }
            }
        }

        fn value(root: &Key, name: &str) -> Option<String> {
            root.open(RUN).and_then(|key| key.get_string(name)).ok()
        }

        fn task_manager(root: &Key, name: &str) -> Option<Vec<u8>> {
            let value = root.open(APPROVED).and_then(|key| key.get_value(name));
            value.ok().map(|v| v.to_vec())
        }

        fn quoted() -> Option<String> {
            Some(format!("\"{EXE}\" --at-login"))
        }

        /// Whether a write to the machine's keys worked. Without administrator rights it
        /// fails, and the test skips that part. CI runs as administrator, so there it must not.
        fn as_administrator(r: windows_registry::Result<()>) -> bool {
            let ok = r.is_ok();
            assert!(
                ok || std::env::var_os("CI").is_none(),
                "CI runs as administrator"
            );
            ok
        }

        /// Writes the entry an older build wrote as administrator: the machine's, unquoted.
        fn older_machine_entry(name: &str, program: &str) -> bool {
            as_administrator(
                LOCAL_MACHINE
                    .create(RUN)
                    .and_then(|key| key.set_string(name, format!("{program} --at-login"))),
            )
        }

        /// Turns the entry off as Task Manager does: 3, then the time.
        fn turn_off_in_task_manager(root: &Key, name: &str) -> windows_registry::Result<()> {
            let off = [3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
            root.create(APPROVED)?.set_bytes(name, Type::Bytes, &off)
        }

        #[test]
        fn the_entry_is_the_current_users_with_its_path_quoted() {
            let entry = Entry::new();
            let item = Item::with(&entry.0, EXE);
            item.enable().unwrap();
            assert_eq!(value(CURRENT_USER, &entry.0), quoted());
            // Also as administrator, as on CI: the machine's would start it for every user.
            assert_eq!(value(LOCAL_MACHINE, &entry.0), None);
            assert!(item.is_enabled());
            // Each launch of a release build writes it again, the same.
            item.enable().unwrap();
            assert_eq!(value(CURRENT_USER, &entry.0), quoted());

            item.disable().unwrap();
            assert_eq!(value(CURRENT_USER, &entry.0), None);
            assert!(!item.is_enabled());
            // Off again is fine.
            item.disable().unwrap();
        }

        #[test]
        fn an_entry_turned_off_in_task_manager_is_off_until_turned_on() {
            let entry = Entry::new();
            let item = Item::with(&entry.0, EXE);
            item.enable().unwrap();
            turn_off_in_task_manager(CURRENT_USER, &entry.0).unwrap();
            assert!(!item.is_enabled());
            item.enable().unwrap();
            assert!(item.is_enabled());
        }

        #[test]
        fn turning_it_on_as_administrator_moves_the_older_machine_entry() {
            let entry = Entry::new();
            if !older_machine_entry(&entry.0, EXE) {
                return;
            }
            let item = Item::with(&entry.0, EXE);
            assert!(item.is_enabled());
            item.enable().unwrap();
            assert_eq!(value(LOCAL_MACHINE, &entry.0), None);
            assert_eq!(value(CURRENT_USER, &entry.0), quoted());
        }

        #[test]
        fn an_older_machine_entry_turned_off_in_task_manager_is_on_once_turned_on() {
            // Its Task Manager state is the machine's: it must not count for the current
            // user's entry, nor stay behind once the entry moves.
            let entry = Entry::new();
            if !older_machine_entry(&entry.0, EXE)
                || !as_administrator(turn_off_in_task_manager(LOCAL_MACHINE, &entry.0))
            {
                return;
            }
            let item = Item::with(&entry.0, EXE);
            assert!(!item.is_enabled());
            item.enable().unwrap();
            assert!(item.is_enabled());
            assert_eq!(value(LOCAL_MACHINE, &entry.0), None);
            assert_eq!(task_manager(LOCAL_MACHINE, &entry.0), None);
            assert_eq!(value(CURRENT_USER, &entry.0), quoted());
        }

        #[test]
        fn turning_it_off_as_administrator_removes_the_older_machine_entry() {
            let entry = Entry::new();
            if !older_machine_entry(&entry.0, EXE) {
                return;
            }
            let item = Item::with(&entry.0, EXE);
            item.disable().unwrap();
            assert_eq!(value(LOCAL_MACHINE, &entry.0), None);
            assert!(!item.is_enabled());
        }

        #[test]
        fn a_machine_entry_of_another_program_is_never_touched() {
            let entry = Entry::new();
            let other = r"C:\Program Files\Other\other.exe";
            if !older_machine_entry(&entry.0, other)
                || !as_administrator(turn_off_in_task_manager(LOCAL_MACHINE, &entry.0))
            {
                return;
            }
            let theirs = Some(format!("{other} --at-login"));
            let item = Item::with(&entry.0, EXE);
            // It does not start this program, so it is not this app's start at login.
            assert!(!item.is_enabled());

            item.enable().unwrap();
            assert_eq!(value(LOCAL_MACHINE, &entry.0), theirs);
            assert!(task_manager(LOCAL_MACHINE, &entry.0).is_some());
            assert_eq!(value(CURRENT_USER, &entry.0), quoted());
            // Its Task Manager state is the machine's: the current user's entry is on.
            assert!(item.is_enabled());

            // As administrator, as on CI, turning it off still leaves it.
            item.disable().unwrap();
            assert_eq!(value(CURRENT_USER, &entry.0), None);
            assert_eq!(value(LOCAL_MACHINE, &entry.0), theirs);
            assert!(task_manager(LOCAL_MACHINE, &entry.0).is_some());
            assert!(!item.is_enabled());
        }
    }
}

/// SMAppService, the launch's Apple event, and the LaunchAgent older builds wrote.
#[cfg(target_os = "macos")]
mod macos {
    use std::path::{Path, PathBuf};

    use objc2::rc::Retained;
    use objc2::{available, msg_send};
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSString, NSURL};
    use objc2_service_management::{
        SMAppService, SMAppServiceStatus, kSMErrorAlreadyRegistered, kSMErrorJobNotFound,
        kSMErrorLaunchDeniedByUser,
    };
    use tauri::{AppHandle, Runtime};

    use super::{
        AT_LOGIN, ERROR_ALREADY_REGISTERED, ERROR_LAUNCH_DENIED_BY_USER, LaunchEvent, Legacy,
        Migration, PROP_DATA, ServiceError, TurnOn, agent_label, has_flag, may_unload, migration,
        removes_legacy, turn_on,
    };

    // The codes `turn_on` checks are the framework's.
    const _: () = assert!(ERROR_LAUNCH_DENIED_BY_USER == kSMErrorLaunchDeniedByUser as isize);
    const _: () = assert!(ERROR_ALREADY_REGISTERED == kSMErrorAlreadyRegistered as isize);

    /// The Apple event macOS launched the app with, while it is current.
    pub fn launch_event() -> Option<LaunchEvent> {
        let event = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent()?;
        Some(describe(&event))
    }

    fn describe(event: &NSAppleEventDescriptor) -> LaunchEvent {
        // These three take or return four-character codes (UInt32), which objc2-foundation
        // binds only with the CoreServices crate.
        let class: u32 = unsafe { msg_send![event, eventClass] };
        let id: u32 = unsafe { msg_send![event, eventID] };
        let prop: Option<Retained<NSAppleEventDescriptor>> =
            unsafe { msg_send![event, paramDescriptorForKeyword: PROP_DATA] };
        LaunchEvent {
            class,
            id,
            prop: prop.map(|p| p.enumCodeValue()),
        }
    }

    pub fn open_login_items() {
        if available!(macos = 13.0) {
            unsafe { SMAppService::openSystemSettingsLoginItems() };
        }
    }

    /// The app as its own login item, with the LaunchAgent an older build may have left.
    pub struct Item {
        service: Retained<SMAppService>,
        /// The LaunchAgent's label and file name (see `agent_label`).
        label: String,
        /// The app's bundle identifier.
        identifier: String,
    }

    impl Item {
        /// None before macOS 13, which has no SMAppService.
        pub fn new<R: Runtime>(app: &AppHandle<R>) -> Option<Self> {
            if !available!(macos = 13.0) {
                return None;
            }
            Some(Self {
                service: unsafe { SMAppService::mainAppService() },
                label: agent_label(&app.config().identifier).to_string(),
                identifier: app.config().identifier.clone(),
            })
        }

        fn status(&self) -> SMAppServiceStatus {
            unsafe { self.service.status() }
        }

        pub fn is_enabled(&self) -> bool {
            // A LaunchAgent that could not move yet still starts the app.
            self.status() == SMAppServiceStatus::Enabled || self.legacy() == Legacy::On
        }

        fn needs_approval(&self) -> bool {
            self.status() == SMAppServiceStatus::RequiresApproval
        }

        fn turn_on(&self) -> TurnOn {
            turn_on(|| self.needs_approval(), || self.register())
        }

        pub fn enable(&self) -> TurnOn {
            let outcome = self.turn_on();
            if outcome == TurnOn::On {
                // One login item only: a LaunchAgent left too would start the app twice.
                self.remove_legacy();
            }
            outcome
        }

        pub fn disable(&self) -> Result<(), String> {
            let r = match self.status() {
                SMAppServiceStatus::NotRegistered | SMAppServiceStatus::NotFound => Ok(()),
                _ => match unsafe { self.service.unregisterAndReturnError() } {
                    Err(e) if e.code() != kSMErrorJobNotFound as isize => {
                        Err(e.localizedDescription().to_string())
                    }
                    _ => Ok(()),
                },
            };
            self.remove_legacy();
            r
        }

        pub fn migrate(&self, release: bool) {
            let registered = self.status() == SMAppServiceStatus::Enabled;
            match migration(release, self.legacy(), registered) {
                Migration::Nothing => {}
                Migration::Register => {
                    // No System Settings here: the person did not ask for anything.
                    let outcome = self.turn_on();
                    if removes_legacy(&outcome) {
                        self.remove_legacy();
                    } else if let TurnOn::Failed(e) = outcome {
                        eprintln!("start at login: could not move the LaunchAgent: {e}");
                    }
                }
                Migration::Remove => self.remove_legacy(),
            }
        }

        /// Registers the app, unless it is already on.
        fn register(&self) -> Result<(), ServiceError> {
            if self.status() == SMAppServiceStatus::Enabled {
                return Ok(());
            }
            unsafe { self.service.registerAndReturnError() }.map_err(|e| ServiceError {
                code: e.code(),
                message: e.localizedDescription().to_string(),
            })
        }

        /// `~/Library/LaunchAgents/<label>.plist`, the file the autostart plugin writes.
        fn legacy_path(&self) -> Option<PathBuf> {
            let dir = dirs::home_dir()?.join("Library").join("LaunchAgents");
            Some(dir.join(format!("{}.plist", self.label)))
        }

        /// The LaunchAgent, when it is there and is this app's.
        fn legacy_plist(&self) -> Option<PathBuf> {
            let path = self.legacy_path()?;
            let value = plist::Value::from_file(&path).ok()?;
            let exe = std::env::current_exe().ok()?;
            is_our_agent(&value, &self.label, &exe, &self.identifier).then_some(path)
        }

        fn legacy(&self) -> Legacy {
            let Some(path) = self.legacy_plist() else {
                return Legacy::None;
            };
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            match unsafe { SMAppService::statusForLegacyURL(&url) } {
                SMAppServiceStatus::RequiresApproval => Legacy::Off,
                _ => Legacy::On,
            }
        }

        /// Deletes this app's LaunchAgent, then unloads its job when that is safe.
        fn remove_legacy(&self) {
            let Some(path) = self.legacy_plist() else {
                return;
            };
            if let Err(e) = std::fs::remove_file(&path) {
                eprintln!("start at login: could not remove the LaunchAgent: {e}");
                return;
            }
            let xpc = std::env::var("XPC_SERVICE_NAME").ok();
            if may_unload(has_flag(), xpc.as_deref(), &self.label) {
                let uid = unsafe { libc::getuid() };
                // Fails when the job is not loaded, which is fine.
                let _ = std::process::Command::new("/bin/launchctl")
                    .arg("bootout")
                    .arg(format!("gui/{uid}/{}", self.label))
                    .output();
            }
        }
    }

    /// The keys auto-launch 0.6 writes into the autostart plugin's LaunchAgent. Every release
    /// since v0.1.0 wrote this shape.
    const AGENT_KEYS: [&str; 4] = [
        "Label",
        "AssociatedBundleIdentifiers",
        "ProgramArguments",
        "RunAtLoad",
    ];

    /// Whether `plist` is the LaunchAgent the autostart plugin wrote for this app. Any other
    /// file is never touched. `label`: its label. `exe`: this process's executable.
    /// `identifier`: this app's bundle identifier.
    ///
    /// The plist must have exactly the plugin's shape, with `ProgramArguments` of
    /// `[<program>, "--at-login"]`, and `<program>` must be
    /// `<X>.app/Contents/MacOS/<exe name>`. Then it is ours only with positive identity:
    /// `<program>` is this executable, or the bundle at `<X>.app` exists and its Info.plist
    /// has this app's identifier (a copy at another path). When the identity cannot be read,
    /// as for a bundle that is gone, the file stays.
    fn is_our_agent(plist: &plist::Value, label: &str, exe: &Path, identifier: &str) -> bool {
        let Some(program) = agent_program(plist, label).map(Path::new) else {
            return false;
        };
        let Some(bundle) = exe.file_name().and_then(|name| bundle_of(program, name)) else {
            return false;
        };
        // The plugin writes the canonical path of the executable.
        if program == exe || exe.canonicalize().is_ok_and(|e| e == program) {
            return true;
        }
        bundle_identifier(bundle).as_deref() == Some(identifier)
    }

    /// The program of `plist` when it has exactly the shape the autostart plugin writes for an
    /// app named `label`.
    fn agent_program<'a>(plist: &'a plist::Value, label: &str) -> Option<&'a str> {
        let dict = plist.as_dictionary()?;
        if dict.len() != AGENT_KEYS.len() || !AGENT_KEYS.iter().all(|k| dict.contains_key(k)) {
            return None;
        }
        let shape = dict.get("Label")?.as_string()? == label
            && dict
                .get("AssociatedBundleIdentifiers")?
                .as_array()?
                .is_empty()
            && dict.get("RunAtLoad")?.as_boolean()?;
        if !shape {
            return None;
        }
        match dict.get("ProgramArguments")?.as_array()?.as_slice() {
            [program, flag] if flag.as_string() == Some(AT_LOGIN) => program.as_string(),
            _ => None,
        }
    }

    /// `<X>.app` when `program` is the absolute path `<X>.app/Contents/MacOS/<exe_name>`.
    fn bundle_of<'a>(program: &'a Path, exe_name: &std::ffi::OsStr) -> Option<&'a Path> {
        use std::path::Component;
        let plain = program
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
        if !program.is_absolute() || !plain || program.file_name()? != exe_name {
            return None;
        }
        let macos = program.parent()?;
        let contents = macos.parent()?;
        let bundle = contents.parent()?;
        let shape = macos.file_name()? == "MacOS"
            && contents.file_name()? == "Contents"
            && bundle.extension()? == "app";
        shape.then_some(bundle)
    }

    /// The `CFBundleIdentifier` in the bundle's `Contents/Info.plist`.
    fn bundle_identifier(bundle: &Path) -> Option<String> {
        let info = plist::Value::from_file(bundle.join("Contents").join("Info.plist")).ok()?;
        let id = info
            .as_dictionary()?
            .get("CFBundleIdentifier")?
            .as_string()?;
        Some(id.to_string())
    }

    #[cfg(test)]
    mod tests {
        use std::path::Path;

        use objc2::rc::Retained;
        use objc2::runtime::AnyObject;
        use objc2::{ClassType, msg_send};
        use objc2_foundation::NSAppleEventDescriptor;

        use super::super::{AT_LOGIN, LAUNCHED_AS_LOGIN_ITEM, PROP_DATA, at_login};
        use super::{AGENT_KEYS, describe, is_our_agent};

        /// An open-application Apple event, built the way loginwindow or Finder sends one.
        fn open_app(prop: Option<u32>) -> Retained<NSAppleEventDescriptor> {
            let target: Option<&AnyObject> = None;
            let event: Retained<NSAppleEventDescriptor> = unsafe {
                msg_send![
                    NSAppleEventDescriptor::class(),
                    appleEventWithEventClass: u32::from_be_bytes(*b"aevt"),
                    eventID: u32::from_be_bytes(*b"oapp"),
                    targetDescriptor: target,
                    returnID: -1i16, // kAutoGenerateReturnID
                    transactionID: 0i32 // kAnyTransactionID
                ]
            };
            if let Some(code) = prop {
                let value = NSAppleEventDescriptor::descriptorWithEnumCode(code);
                let _: () = unsafe {
                    msg_send![&*event, setParamDescriptor: &*value, forKeyword: PROP_DATA]
                };
            }
            event
        }

        #[test]
        fn the_launch_event_is_read_from_a_real_apple_event() {
            let login = describe(&open_app(Some(LAUNCHED_AS_LOGIN_ITEM)));
            assert_eq!(login.prop, Some(LAUNCHED_AS_LOGIN_ITEM));
            assert!(at_login(false, Some(login)));

            let by_hand = describe(&open_app(None));
            assert_eq!(by_hand.prop, None);
            assert!(!at_login(false, Some(by_hand)));
        }

        const EXE: &str = "instabox-bridge";
        const ID: &str = "sh.instabox.bridge";

        /// Makes `<dir>/<name>.app` with its executable, and an Info.plist with `id` when given.
        /// Returns the executable's path.
        fn bundle(dir: &Path, name: &str, id: Option<&str>) -> std::path::PathBuf {
            let contents = dir.join(format!("{name}.app")).join("Contents");
            let macos = contents.join("MacOS");
            std::fs::create_dir_all(&macos).unwrap();
            let exe = macos.join(EXE);
            std::fs::write(&exe, "").unwrap();
            if let Some(id) = id {
                let mut info = plist::Dictionary::new();
                info.insert("CFBundleIdentifier".into(), id.into());
                plist::Value::Dictionary(info)
                    .to_file_xml(contents.join("Info.plist"))
                    .unwrap();
            }
            exe
        }

        /// The LaunchAgent auto-launch 0.6 writes for the autostart plugin, byte for byte.
        fn agent(label: &str, program: &Path) -> plist::Value {
            let xml = format!(
                "{}\n{}\n\
                <plist version=\"1.0\">\n  \
                <dict>\n  \
                    <key>Label</key>\n  \
                    <string>{label}</string>\n  \
                    <key>AssociatedBundleIdentifiers</key>\n  \
                    <array></array>\n  \
                    <key>ProgramArguments</key>\n  \
                    <array><string>{}</string><string>--at-login</string></array>\n  \
                    <key>RunAtLoad</key>\n  \
                    <true/>\n  \
                </dict>\n\
                </plist>",
                r#"<?xml version="1.0" encoding="UTF-8"?>"#,
                r#"<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">"#,
                program.display(),
            );
            plist::Value::from_reader_xml(xml.as_bytes()).unwrap()
        }

        fn edit(mut plist: plist::Value, f: impl FnOnce(&mut plist::Dictionary)) -> plist::Value {
            f(plist.as_dictionary_mut().unwrap());
            plist
        }

        fn ours(plist: &plist::Value, exe: &Path) -> bool {
            is_our_agent(plist, "Instabox", exe, ID)
        }

        /// This app's executable, in a bundle with this app's identifier.
        fn installed(dir: &Path) -> std::path::PathBuf {
            bundle(&dir.join("Applications"), "Instabox", Some(ID))
        }

        #[test]
        fn the_agent_of_this_executable_is_ours() {
            let dir = tempfile::tempdir().unwrap();
            // No Info.plist needed: it runs this very executable.
            let exe = bundle(dir.path(), "Instabox", None);
            // The plugin writes the canonical path (/private/var for /var on macOS).
            assert!(ours(&agent("Instabox", &exe.canonicalize().unwrap()), &exe));
            assert!(ours(&agent("Instabox", &exe), &exe));
            // Instabox Preview has its own file and label.
            assert!(!is_our_agent(
                &agent("Instabox", &exe),
                "Instabox Preview",
                &exe,
                "sh.instabox.bridge.preview"
            ));
        }

        #[test]
        fn the_agent_of_a_bundle_that_is_gone_is_not_ours() {
            // Moved or deleted: nothing says whose it was, so the file stays.
            let dir = tempfile::tempdir().unwrap();
            let exe = installed(dir.path());
            let gone = dir.path().join("old/Instabox.app/Contents/MacOS").join(EXE);
            assert!(!ours(&agent("Instabox", &gone), &exe));
        }

        #[test]
        fn the_agent_of_our_bundle_at_another_path_is_ours() {
            let dir = tempfile::tempdir().unwrap();
            let exe = installed(dir.path());
            let copy = bundle(&dir.path().join("copy"), "Instabox 2", Some(ID));
            assert!(ours(&agent("Instabox", &copy), &exe));
        }

        #[test]
        fn the_agent_of_the_app_before_its_rename_is_ours() {
            // Instabox.app v0.1.5 or earlier wrote it, and this app runs as InstaADE.app.
            let dir = tempfile::tempdir().unwrap();
            let apps = dir.path().join("Applications");
            let exe = bundle(&apps, "InstaADE", Some(ID));
            let old = bundle(&apps, "Instabox", Some(ID));
            assert!(ours(&agent("Instabox", &old), &exe));
        }

        #[test]
        fn another_bundle_with_an_executable_of_the_same_name_is_not_ours() {
            let dir = tempfile::tempdir().unwrap();
            let exe = installed(dir.path());
            let other = bundle(&dir.path().join("a"), "Instabox", Some("com.example.other"));
            assert!(!ours(&agent("Instabox", &other), &exe));
            let preview = bundle(
                &dir.path().join("b"),
                "Instabox",
                Some("sh.instabox.bridge.preview"),
            );
            assert!(!ours(&agent("Instabox", &preview), &exe));
            // A bundle whose identity cannot be read: no Info.plist, or one that is not a plist.
            let unknown = bundle(&dir.path().join("c"), "Instabox", None);
            assert!(!ours(&agent("Instabox", &unknown), &exe));
            let broken = bundle(&dir.path().join("d"), "Instabox", None);
            let info = broken
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("Info.plist");
            std::fs::write(info, ID).unwrap();
            assert!(!ours(&agent("Instabox", &broken), &exe));
        }

        #[test]
        fn a_program_outside_an_app_bundle_is_not_ours() {
            let dir = tempfile::tempdir().unwrap();
            let exe = installed(dir.path());
            for program in [
                std::path::PathBuf::from("/usr/local/bin").join(EXE),
                dir.path().join("Instabox/Contents/MacOS").join(EXE),
                dir.path().join("Instabox.app/Contents").join(EXE),
                dir.path().join("Instabox.app/Contents/Resources").join(EXE),
                std::path::PathBuf::from("Instabox.app/Contents/MacOS").join(EXE),
                dir.path()
                    .join("x/../Instabox.app/Contents/MacOS")
                    .join(EXE),
                // Another executable name, even in our bundle.
                exe.with_file_name("other"),
            ] {
                assert!(!ours(&agent("Instabox", &program), &exe), "{program:?}");
            }
        }

        #[test]
        fn a_plist_of_another_shape_is_not_ours() {
            let dir = tempfile::tempdir().unwrap();
            let exe = installed(dir.path());
            let good = agent("Instabox", &exe);
            assert!(ours(&good, &exe));
            let extra = edit(good.clone(), |d| {
                d.insert("KeepAlive".into(), true.into());
            });
            assert!(!ours(&extra, &exe));
            for key in AGENT_KEYS {
                let missing = edit(good.clone(), |d| {
                    d.remove(key);
                });
                assert!(!ours(&missing, &exe), "without {key}");
            }
            assert!(!is_our_agent(&good, "Other", &exe, ID));
            let not_at_load = edit(good.clone(), |d| {
                d.insert("RunAtLoad".into(), false.into());
            });
            assert!(!ours(&not_at_load, &exe));
            let associated = edit(good.clone(), |d| {
                let ids = vec![plist::Value::from(ID)];
                d.insert("AssociatedBundleIdentifiers".into(), ids.into());
            });
            assert!(!ours(&associated, &exe));
            assert!(!ours(&plist::Value::String("Instabox".into()), &exe));
        }

        #[test]
        fn a_wrong_argument_list_is_not_ours() {
            let dir = tempfile::tempdir().unwrap();
            let exe = installed(dir.path());
            assert!(ours(&agent("Instabox", &exe), &exe));
            let program = plist::Value::from(exe.display().to_string());
            for args in [
                vec![program.clone(), "--hidden".into()],
                vec![program.clone()],
                vec![program.clone(), AT_LOGIN.into(), "--hidden".into()],
                vec![AT_LOGIN.into(), program.clone()],
            ] {
                let plist = edit(agent("Instabox", &exe), |d| {
                    d.insert("ProgramArguments".into(), args.clone().into());
                });
                assert!(!ours(&plist, &exe), "{args:?}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_debug_build_never_touches_the_login_item() {
        for marked in [false, true] {
            for enabled in [false, true] {
                assert_eq!(startup(false, marked, enabled), Startup::Keep);
            }
        }
    }

    #[test]
    fn the_first_release_launch_turns_it_on() {
        assert_eq!(startup(true, false, false), Startup::TurnOn);
        assert_eq!(startup(true, false, true), Startup::TurnOn);
    }

    #[test]
    fn after_the_default_the_choice_stands() {
        assert_eq!(startup(true, true, false), Startup::Keep);
        assert_eq!(startup(true, true, true), Startup::Rewrite);
    }

    #[test]
    fn the_four_character_codes_match_the_headers() {
        // The hex values AERegistry.h and AppleEvents.h give.
        assert_eq!(PROP_DATA, 0x7072_6474);
        assert_eq!(LAUNCHED_AS_LOGIN_ITEM, 0x6C67_6974);
        assert_eq!(CORE_EVENT_CLASS, 0x6165_7674);
        assert_eq!(OPEN_APPLICATION, 0x6F61_7070);
    }

    fn open_app(prop: Option<&[u8; 4]>) -> Option<LaunchEvent> {
        Some(LaunchEvent {
            class: CORE_EVENT_CLASS,
            id: OPEN_APPLICATION,
            prop: prop.map(|p| u32::from_be_bytes(*p)),
        })
    }

    #[test]
    fn a_login_item_launch_stays_in_the_menu_bar() {
        // macOS opened the app as a login item (SMAppService).
        assert!(at_login(false, open_app(Some(b"lgit"))));
        // The autostart plugin's item passed the flag.
        assert!(at_login(true, None));
        assert!(at_login(true, open_app(None)));
    }

    #[test]
    fn a_launch_by_hand_opens_the_popover() {
        // Finder, Spotlight and `open` send the open-application event without the mark.
        assert!(!at_login(false, open_app(None)));
        // A service item is not a login item.
        assert!(!at_login(false, open_app(Some(b"svit"))));
        // No Apple event at all, as on Windows.
        assert!(!at_login(false, None));
        // The mark counts only on the open-application event.
        let reopen = LaunchEvent {
            class: CORE_EVENT_CLASS,
            id: u32::from_be_bytes(*b"rapp"),
            prop: Some(LAUNCHED_AS_LOGIN_ITEM),
        };
        assert!(!at_login(false, Some(reopen)));
        let other_class = LaunchEvent {
            class: u32::from_be_bytes(*b"GURL"),
            id: OPEN_APPLICATION,
            prop: Some(LAUNCHED_AS_LOGIN_ITEM),
        };
        assert!(!at_login(false, Some(other_class)));
    }

    fn service_error(code: isize) -> ServiceError {
        ServiceError {
            code,
            message: format!("error {code}"),
        }
    }

    #[test]
    fn an_item_waiting_for_approval_goes_to_system_settings_without_registering() {
        let outcome = turn_on(|| true, || panic!("registered while waiting for approval"));
        assert_eq!(outcome, TurnOn::Approval);
    }

    #[test]
    fn a_launch_denied_by_the_user_goes_to_system_settings() {
        let outcome = turn_on(|| false, || Err(service_error(ERROR_LAUNCH_DENIED_BY_USER)));
        assert_eq!(outcome, TurnOn::Approval);
    }

    #[test]
    fn a_registered_item_is_on() {
        assert_eq!(turn_on(|| false, || Ok(())), TurnOn::On);
        // Already registered counts as done.
        let already = turn_on(|| false, || Err(service_error(ERROR_ALREADY_REGISTERED)));
        assert_eq!(already, TurnOn::On);
    }

    #[test]
    fn a_registered_item_that_still_waits_for_approval_goes_to_system_settings() {
        // The status is read before and after registering.
        let reads = std::cell::Cell::new(0);
        let needs_approval = || {
            reads.set(reads.get() + 1);
            reads.get() > 1
        };
        assert_eq!(turn_on(needs_approval, || Ok(())), TurnOn::Approval);
    }

    #[test]
    fn another_register_error_fails_with_its_message() {
        // kSMErrorInvalidSignature.
        let outcome = turn_on(|| false, || Err(service_error(3)));
        assert_eq!(outcome, TurnOn::Failed("error 3".into()));
    }

    #[test]
    fn the_launch_agent_goes_unless_registering_failed() {
        assert!(removes_legacy(&TurnOn::On));
        // The person declined the app's login item: off, as for a LaunchAgent turned off.
        assert!(removes_legacy(&TurnOn::Approval));
        // It still starts the app at login; the next launch tries again.
        assert!(!removes_legacy(&TurnOn::Failed("error 3".into())));
    }

    #[test]
    fn a_debug_build_moves_no_launch_agent() {
        for legacy in [Legacy::None, Legacy::On, Legacy::Off] {
            for registered in [false, true] {
                assert_eq!(migration(false, legacy, registered), Migration::Nothing);
            }
        }
    }

    #[test]
    fn a_launch_agent_that_was_on_moves_to_the_app_item() {
        assert_eq!(migration(true, Legacy::On, false), Migration::Register);
        // Moved before, but the file is back (an older build ran again): only remove it.
        assert_eq!(migration(true, Legacy::On, true), Migration::Remove);
    }

    #[test]
    fn a_launch_agent_turned_off_in_system_settings_stays_off() {
        assert_eq!(migration(true, Legacy::Off, false), Migration::Remove);
        assert_eq!(migration(true, Legacy::Off, true), Migration::Remove);
    }

    #[test]
    fn without_a_launch_agent_nothing_moves() {
        assert_eq!(migration(true, Legacy::None, false), Migration::Nothing);
        assert_eq!(migration(true, Legacy::None, true), Migration::Nothing);
    }

    #[test]
    fn the_job_that_started_this_process_is_not_unloaded() {
        // Opened by hand while the job from login is still loaded.
        assert!(may_unload(
            false,
            Some("application.sh.instabox.bridge.1.2"),
            "Instabox"
        ));
        assert!(may_unload(false, None, "Instabox"));
        // Started by the job: by its flag, or by the label launchd sets.
        assert!(!may_unload(true, None, "Instabox"));
        assert!(!may_unload(false, Some("Instabox"), "Instabox"));
        assert!(!may_unload(
            false,
            Some("Instabox Preview"),
            "Instabox Preview"
        ));
    }

    #[test]
    fn a_run_entry_starts_this_program_with_its_path_quoted_or_not() {
        let exe = r"C:\Users\Jane Doe\AppData\Local\InstaADE\instabox-bridge.exe";
        // v0.1.16 and earlier left it unquoted in the machine's key, as administrator.
        assert!(runs(&format!("{exe} --at-login"), exe));
        assert!(runs(&format!("\"{exe}\" --at-login"), exe));
        assert!(runs(exe, exe));
        assert!(!runs(r"C:\Other\app.exe --at-login", exe));
        assert!(!runs(&format!("{exe}.bak --at-login"), exe));
        assert!(!runs(&format!("\"{exe}.bak\" --at-login"), exe));
    }

    #[test]
    fn the_launch_agent_keeps_the_label_older_releases_gave_it() {
        // v0.1.5 and earlier wrote ~/Library/LaunchAgents/<productName>.plist.
        assert_eq!(agent_label("sh.instabox.bridge"), "Instabox");
        assert_eq!(
            agent_label("sh.instabox.bridge.preview"),
            "Instabox Preview"
        );
    }

    #[test]
    fn mark_makes_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config").join(DEFAULT_MARKER);
        mark(&path).unwrap();
        assert!(path.exists());
    }
}
