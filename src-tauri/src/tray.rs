//! The menu-bar tray. A left click opens the popover window under the icon; a right click
//! shows a menu with one item per sandbox, then Open and Quit.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, LogicalPosition, Manager, Rect, WebviewWindow, Window};

use crate::ade::{Ade, Open};
use crate::app::{AppState, Core};
use crate::sandbox::view::{SandboxView, ViewState};

const TRAY_ID: &str = "main";
pub const MAIN_WINDOW: &str = "main";

/// One sandbox in the tray menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayRow {
    pub id: String,
    pub label: String,
    pub connected: bool,
    /// The ADE its Open item opens.
    pub ade: Ade,
    pub action: Option<TrayAction>,
}

/// The Pause or Resume item of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Pause,
    Resume,
}

/// The row title: a filled dot for a sandbox that is up or changing, an empty one for a
/// paused or stopped sandbox.
pub fn row_label(name: &str, state: ViewState) -> String {
    let dot = match state {
        ViewState::Paused | ViewState::Stopped => '\u{25CB}',
        _ => '\u{25CF}',
    };
    format!("{dot} {name}")
}

/// The submenu item that opens the ADE's app. An unconnected sandbox is connected first.
pub fn open_label(ade: Ade, connected: bool) -> String {
    if connected {
        format!("Open in {}", ade.name())
    } else {
        format!("Connect to {}", ade.name())
    }
}

/// The ADE a row's Open item opens: the first the sandbox is marked with, else the default.
/// It is ready to open when the sandbox has it, and for a pairing ADE (T3) when this computer
/// connected it; else the item connects it first.
fn open_target(s: &SandboxView) -> (Ade, bool) {
    let ade = s.ades.first().copied().unwrap_or_default();
    let ready = s.ades.contains(&ade)
        && match ade.open() {
            Open::Pair(_) => s.connected,
            Open::Link(_) => true,
            Open::SshHost(_) => true,
            Open::Host(_) => true,
            Open::Terminal(_) => true,
        };
    (ade, ready)
}

pub fn tray_rows(state: &AppState) -> Vec<TrayRow> {
    state
        .sandboxes
        .iter()
        // Amp runs the sandboxes of Amp orbs: pausing them here would break its threads.
        .filter(|s| s.role.is_none())
        .map(|s| TrayRow {
            id: s.id.clone(),
            label: row_label(&s.name, s.state),
            connected: open_target(s).1,
            ade: open_target(s).0,
            action: match s.state {
                ViewState::Running => Some(TrayAction::Pause),
                ViewState::Paused | ViewState::Stopped => Some(TrayAction::Resume),
                _ => None,
            },
        })
        .collect()
}

/// What the menu shows now, so an unchanged menu is not rebuilt on every refresh.
#[derive(Default)]
pub struct TrayMemo(Mutex<Option<Vec<TrayRow>>>);

/// When the popover last hid because it lost focus.
#[derive(Default)]
pub struct HiddenAt(Mutex<Option<Instant>>);

/// How long after `start_window_drag` a compositor-grab `Focused(false)` is attributed to
/// that drag (on Mutter Wayland it arrives in ~5–15 ms).
#[cfg(any(target_os = "linux", test))]
const DRAG_START_WINDOW: Duration = Duration::from_millis(500);

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum DragPhase {
    #[default]
    Idle,
    /// `start_window_drag` ran; waiting for the compositor's grab-induced `Focused(false)`.
    Pending(Instant),
    /// The compositor took the drag grab and has not returned focus (`Focused(true)`) yet.
    Active,
}

/// Pure state machine deciding when a Linux `Focused(false)` belongs to an in-flight
/// interactive window drag or an in-process GTK popup grab (`<select>`, context menu) rather
/// than the user switching away from the popover.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct LinuxBlurState {
    drag: DragPhase,
    popup_suppressed: bool,
}

#[cfg(any(target_os = "linux", test))]
impl LinuxBlurState {
    fn begin_drag(&mut self, now: Instant) {
        self.drag = DragPhase::Pending(now);
    }

    fn end_drag(&mut self) {
        self.drag = DragPhase::Idle;
    }

    fn on_focus(&mut self) {
        // Only end an *Active* drag once the compositor returns focus after the drag grab.
        // Keep `Pending` intact: clicking an unfocused drag region (or Mutter's
        // `meta_window_focus` inside `meta_window_drag_begin`) can deliver `Focused(true)`
        // milliseconds before the drag grab's `Focused(false)`.
        if self.drag == DragPhase::Active {
            self.drag = DragPhase::Idle;
        }
        self.popup_suppressed = false;
    }

    fn on_hide(&mut self) {
        self.drag = DragPhase::Idle;
        self.popup_suppressed = false;
    }

    /// Returns `true` when `Focused(false)` should be suppressed instead of hiding the popover.
    fn should_suppress_blur(&mut self, now: Instant, popup_grab: bool) -> bool {
        if popup_grab {
            self.popup_suppressed = true;
            return true;
        }
        match self.drag {
            DragPhase::Pending(started) if now.duration_since(started) < DRAG_START_WINDOW => {
                self.drag = DragPhase::Active;
                true
            }
            DragPhase::Pending(_) => {
                self.drag = DragPhase::Idle;
                false
            }
            DragPhase::Active => true,
            DragPhase::Idle => false,
        }
    }

    /// Called when GTK reports `WindowState::FOCUSED` cleared (compositor deactivated the
    /// toplevel). Returns `true` if a previously suppressed drag/popup blur should now hide
    /// the popover (e.g. Alt+Tab mid-drag or clicking another window while a `<select>` was open).
    fn on_deactivated(&mut self) -> bool {
        let suppressed = self.drag == DragPhase::Active || self.popup_suppressed;
        self.drag = DragPhase::Idle;
        self.popup_suppressed = false;
        suppressed
    }

    /// Consumes `popup_suppressed` after an in-process GTK popup grab ends without returning
    /// keyboard focus to the popover (handles compositors such as Niri that leave unfocused
    /// windows in the `Activated` state).
    fn take_popup_suppressed(&mut self) -> bool {
        std::mem::take(&mut self.popup_suppressed)
    }
}

/// Managed Linux blur-suppression state.
#[cfg(target_os = "linux")]
#[derive(Default)]
pub struct LinuxBlurGuard(Mutex<LinuxBlurState>);

#[cfg(target_os = "linux")]
impl LinuxBlurGuard {
    fn lock(&self) -> std::sync::MutexGuard<'_, LinuxBlurState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A rectangle in logical points, or in physical pixels where a function says so.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Space between the popover and the icon, and between the popover and the screen edge.
const GAP: f64 = 4.0;
const EDGE: f64 = 8.0;

/// The popover's top-left corner: centered on the icon, kept on the icon's screen. It opens
/// under an icon in the top half of the screen (the macOS menu bar) and above one in the
/// bottom half (a Windows taskbar).
pub fn popover_origin(icon: Bounds, window: (f64, f64), screen: Bounds) -> (f64, f64) {
    let min = screen.x + EDGE;
    let max = screen.x + screen.w - window.0 - EDGE;
    let x = (icon.x + icon.w / 2.0 - window.0 / 2.0)
        .max(min)
        .min(max.max(min));
    let y = if icon.y + icon.h / 2.0 < screen.y + screen.h / 2.0 {
        (icon.y + icon.h + GAP).min((screen.y + screen.h - window.1 - EDGE).max(screen.y + EDGE))
    } else {
        (icon.y - window.1 - GAP).max(screen.y + EDGE)
    };
    (x, y)
}

/// The popover's top-left corner when the icon's place is unknown: the bottom-right corner of
/// the work area, by the Windows notification area.
pub fn corner_origin(window: (f64, f64), work: Bounds) -> (f64, f64) {
    (
        (work.x + work.w - window.0 - EDGE).max(work.x),
        (work.y + work.h - window.1 - EDGE).max(work.y),
    )
}

/// The popover's top-left corner when the macOS menu-bar icon cannot place it: the top-right
/// corner of the work area, just under the menu bar.
pub fn top_corner_origin(window: (f64, f64), work: Bounds) -> (f64, f64) {
    (
        (work.x + work.w - window.0 - EDGE).max(work.x),
        work.y + GAP,
    )
}

/// Whether the icon can place the popover: it has a size and lies wholly on one of the screens.
/// Both are in physical pixels, each at the scale of its own screen, so the icon's own screen
/// compares correctly whatever the scales.
pub fn icon_on_screen(icon: Bounds, screens: &[Bounds]) -> bool {
    icon.w > 0.0
        && icon.h > 0.0
        && screens.iter().any(|s| {
            icon.x >= s.x
                && icon.y >= s.y
                && icon.x + icon.w <= s.x + s.w
                && icon.y + icon.h <= s.y + s.h
        })
}

/// A click on the icon also takes focus from an open popover, which hides it first. Without
/// this check the same click would open it again.
pub fn hid_just_now(last: Option<Instant>, now: Instant) -> bool {
    last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(300))
}

fn logical_size(window: &WebviewWindow) -> tauri::Result<(f64, f64)> {
    let win = window
        .outer_size()?
        .to_logical::<f64>(window.scale_factor()?);
    Ok((win.width, win.height))
}

/// Places the popover by the icon. False when the icon has no place yet, or a place off every
/// screen.
fn place(app: &AppHandle, window: &WebviewWindow, icon: Rect) -> tauri::Result<bool> {
    let p = icon.position.to_physical::<f64>(1.0);
    let mut screen = app.monitor_from_point(p.x, p.y)?;
    // On Windows an icon in the hidden icons flyout reports a place off every screen.
    if cfg!(target_os = "macos") {
        // An icon off every screen opens the popover in the corner instead.
        let s = icon.size.to_physical::<f64>(1.0);
        let screens: Vec<Bounds> = app
            .available_monitors()?
            .iter()
            .map(|m| Bounds {
                x: m.position().x.into(),
                y: m.position().y.into(),
                w: m.size().width.into(),
                h: m.size().height.into(),
            })
            .collect();
        let icon = Bounds {
            x: p.x,
            y: p.y,
            w: s.width,
            h: s.height,
        };
        if !icon_on_screen(icon, &screens) {
            return Ok(false);
        }
        screen = screen.or(app.primary_monitor()?);
    }
    let Some(screen) = screen else {
        return Ok(false);
    };
    let scale = screen.scale_factor();
    let pos = icon.position.to_logical::<f64>(scale);
    let size = icon.size.to_logical::<f64>(scale);
    if size.width == 0.0 {
        return Ok(false);
    }
    let spos = screen.position().to_logical::<f64>(scale);
    let ssize = screen.size().to_logical::<f64>(scale);
    let (x, y) = popover_origin(
        Bounds {
            x: pos.x,
            y: pos.y,
            w: size.width,
            h: size.height,
        },
        logical_size(window)?,
        Bounds {
            x: spos.x,
            y: spos.y,
            w: ssize.width,
            h: ssize.height,
        },
    );
    window.set_position(LogicalPosition::new(x, y))?;
    Ok(true)
}

/// Places the popover in a corner of the main screen's work area: the top-right under the macOS
/// menu bar, the bottom-right by the Windows notification area.
fn place_in_corner(app: &AppHandle, window: &WebviewWindow) -> tauri::Result<()> {
    let Some(screen) = app.primary_monitor()? else {
        return Ok(());
    };
    // The scale `set_position` converts the logical point back with: the window's own on
    // Windows. macOS takes logical points as they are, so it is the screen's own there.
    let scale = if cfg!(target_os = "macos") {
        screen.scale_factor()
    } else {
        window.scale_factor()?
    };
    let corner = if cfg!(target_os = "macos") {
        top_corner_origin
    } else {
        corner_origin
    };
    let area = screen.work_area();
    let pos = area.position.to_logical::<f64>(scale);
    let size = area.size.to_logical::<f64>(scale);
    let (x, y) = corner(
        logical_size(window)?,
        Bounds {
            x: pos.x,
            y: pos.y,
            w: size.width,
            h: size.height,
        },
    );
    window.set_position(LogicalPosition::new(x, y))
}

/// Shows the popover by the icon. `icon` is the clicked icon's place; None looks it up.
pub fn show_popover(app: &AppHandle, icon: Option<Rect>) {
    let Some(w) = app.get_webview_window(MAIN_WINDOW) else {
        return;
    };
    place_popover(app, &w, icon);
    let _ = w.show();
    let _ = w.set_focus();
}

/// Shows the popover by the icon when it is hidden, without the focus: a new next step came
/// while the user works in another window, whose typing must stay there. Showing does not
/// activate the app on macOS (`set_focus` does); on Windows, the system keeps the foreground
/// with the app the user works in.
pub fn reveal_popover(app: &AppHandle) {
    let Some(w) = app.get_webview_window(MAIN_WINDOW) else {
        return;
    };
    if w.is_visible().unwrap_or(false) {
        return;
    }
    place_popover(app, &w, None);
    let _ = w.show();
}

/// Places the popover by the icon at `icon`, else where the icon is, else in a corner.
fn place_popover(app: &AppHandle, w: &WebviewWindow, icon: Option<Rect>) {
    let icon = icon.or_else(|| {
        app.tray_by_id(TRAY_ID)
            .and_then(|t| t.rect().ok().flatten())
    });
    let placed = icon.is_some_and(|icon| place(app, w, icon).unwrap_or(false));
    // Windows keeps a new tray icon in the hidden icons flyout, where it has no place. On
    // macOS the icon may not be laid out yet, or a full menu bar may hide it behind the notch.
    if !placed {
        let _ = place_in_corner(app, w);
    }
}

/// The user hid the popover: a next step holds it no longer (`Core::release_popover`).
pub fn release(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    if let Some(guard) = app.try_state::<LinuxBlurGuard>() {
        guard.lock().on_hide();
    }
    if let Some(core) = app.try_state::<Arc<Core>>() {
        core.release_popover();
    }
}

/// Hides the popover at the user's word (Escape), also while a next step holds it. The step
/// stays on its sandbox.
pub fn hide_popover(app: &AppHandle) {
    release(app);
    if let Some(w) = app.get_webview_window(MAIN_WINDOW) {
        let _ = w.hide();
    }
}

/// Starts a window drag from a `data-tauri-drag-region` on Linux, recording the drag before
/// handing off to the compositor so its grab-induced `Focused(false)` does not hide the popover.
#[tauri::command]
pub fn start_window_drag(window: Window) {
    #[cfg(target_os = "linux")]
    if let Some(guard) = window.app_handle().try_state::<LinuxBlurGuard>() {
        guard.lock().begin_drag(Instant::now());
    }
    let _ = window.start_dragging();
}

/// Clears a pending drag if the pointer button was released inside the webview before the
/// compositor started a move grab (e.g. a quick click on empty header space).
#[tauri::command]
pub fn end_window_drag(app: AppHandle) {
    #[cfg(target_os = "linux")]
    if let Some(guard) = app.try_state::<LinuxBlurGuard>() {
        guard.lock().end_drag();
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
}

/// Clears Linux drag/popup blur suppression once the compositor returns focus to the popover.
#[cfg(target_os = "linux")]
pub fn on_focus(window: &Window) {
    if window.label() != MAIN_WINDOW {
        return;
    }
    if let Some(guard) = window.app_handle().try_state::<LinuxBlurGuard>() {
        guard.lock().on_focus();
    }
}

/// Capture-phase drag-region listener on Linux: intercepts left single-clicks on
/// `data-tauri-drag-region` before Tauri's bubble-phase `drag.js` so `start_window_drag`
/// records the drag in Rust before `window.start_dragging()` triggers the compositor grab.
#[cfg(target_os = "linux")]
pub fn linux_drag_plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    const SCRIPT: &str = r#"(function () {
  const ATTR = 'data-tauri-drag-region';
  const CLICKABLE = new Set(['A', 'BUTTON', 'INPUT', 'SELECT', 'TEXTAREA', 'LABEL', 'SUMMARY']);
  const ROLES = new Set(['button', 'link', 'menuitem', 'tab', 'checkbox', 'radio', 'switch', 'option']);
  function isClickable(el) {
    return CLICKABLE.has(el.tagName)
      || (el.hasAttribute('contenteditable') && el.getAttribute('contenteditable') !== 'false')
      || (el.hasAttribute('tabindex') && el.getAttribute('tabindex') !== '-1')
      || ROLES.has(el.getAttribute('role'));
  }
  function isDragRegion(path) {
    for (const el of path) {
      if (!(el instanceof HTMLElement)) continue;
      const attr = el.getAttribute(ATTR);
      if (isClickable(el) && attr === null) return false;
      if (attr === null) continue;
      if (attr === 'false') return false;
      if (attr === 'deep') return true;
      if (attr === '' || attr === 'true') return el === path[0];
    }
    return false;
  }
  let dragPending = false;
  document.addEventListener('mousedown', (e) => {
    if (e.button === 0 && e.detail === 1 && isDragRegion(e.composedPath())) {
      e.preventDefault();
      e.stopImmediatePropagation();
      dragPending = true;
      window.__TAURI_INTERNALS__.invoke('start_window_drag');
    }
  }, true);
  document.addEventListener('mouseup', () => {
    if (!dragPending) return;
    dragPending = false;
    window.__TAURI_INTERNALS__.invoke('end_window_drag');
  }, true);
})();"#;
    tauri::plugin::Builder::new("linux-drag")
        .js_init_script(SCRIPT)
        .build()
}

/// Whether an in-process GTK popup (such as a WebKitGTK `<select>` or context `GtkMenu`)
/// currently holds the GTK grab for this window.
#[cfg(target_os = "linux")]
fn has_active_gtk_popup(main_window: &gtk::ApplicationWindow) -> bool {
    use gtk::prelude::*;
    let Some(grab) = gtk::grab_get_current() else {
        return false;
    };
    let Some(toplevel) = grab
        .toplevel()
        .and_then(|w| w.downcast::<gtk::Window>().ok())
    else {
        return false;
    };
    toplevel.is_visible()
        && toplevel.upcast_ref::<gtk::Widget>() != main_window.upcast_ref::<gtk::Widget>()
        && gtk::prelude::GtkWindowExt::type_(&toplevel) == gtk::WindowType::Popup
        && toplevel.transient_for().is_none_or(|parent| {
            parent.upcast_ref::<gtk::Widget>() == main_window.upcast_ref::<gtk::Widget>()
        })
}

#[cfg(target_os = "linux")]
fn should_suppress_linux_blur(window: &Window) -> bool {
    let app = window.app_handle();
    let Some(guard) = app.try_state::<LinuxBlurGuard>() else {
        return false;
    };
    let popup_grab = window
        .gtk_window()
        .ok()
        .is_some_and(|gtk_win| has_active_gtk_popup(&gtk_win));
    guard
        .lock()
        .should_suppress_blur(Instant::now(), popup_grab)
}

/// Wires Linux GTK signals to catch focus losses that happen while a drag or popup grab was
/// suppressing `Focused(false)`:
/// - `window-state-event` (`WindowState::FOCUSED` cleared) catches Alt+Tab mid-drag or clicking
///   another window while a native `<select>` popup is open on Mutter/KWin/EWMH WMs.
/// - `grab-notify` catches dismissing a native `<select>` popup by clicking another window even
///   on compositors (like Niri) that keep unfocused windows `Activated`.
#[cfg(target_os = "linux")]
pub fn watch_linux_blur(app: &AppHandle) {
    use gtk::prelude::*;
    let Some(w) = app.get_webview_window(MAIN_WINDOW) else {
        return;
    };
    let Ok(gtk_win) = w.gtk_window() else {
        return;
    };

    let h = app.clone();
    gtk_win.connect_window_state_event(move |win, event| {
        if win.is_visible()
            && event
                .changed_mask()
                .contains(gtk::gdk::WindowState::FOCUSED)
            && !event
                .new_window_state()
                .contains(gtk::gdk::WindowState::FOCUSED)
            && h.try_state::<LinuxBlurGuard>()
                .is_some_and(|g| g.lock().on_deactivated())
            && let Some(w) = h.get_webview_window(MAIN_WINDOW)
        {
            hide_now_on_blur(&w.as_ref().window());
        }
        gtk::glib::Propagation::Proceed
    });

    let h = app.clone();
    gtk_win.connect_grab_notify(move |win, was_grabbed| {
        if !was_grabbed {
            return;
        }
        let h = h.clone();
        let win = win.clone();
        // Wait briefly so the compositor can deliver `wl_keyboard::enter` (`Focused(true)`)
        // when the user picks an option or presses Escape inside the popup.
        gtk::glib::timeout_add_local_once(Duration::from_millis(50), move || {
            if !win.is_visible() || win.has_toplevel_focus() || has_active_gtk_popup(&win) {
                return;
            }
            if h.try_state::<LinuxBlurGuard>()
                .is_some_and(|g| g.lock().take_popup_suppressed())
                && let Some(w) = h.get_webview_window(MAIN_WINDOW)
            {
                hide_now_on_blur(&w.as_ref().window());
            }
        });
    });
}

/// A click on the menu bar icon hides a popover that shows, else shows it. Either way it ends
/// every hold (`Core::release_popover`), also one an Open from the tray menu left while the
/// popover was hidden, so the popover hides on blur again.
fn toggle_popover(app: &AppHandle, icon: Rect) {
    let Some(w) = app.get_webview_window(MAIN_WINDOW) else {
        return;
    };
    release(app);
    if w.is_visible().unwrap_or(false) {
        hide_popover(app);
        return;
    }
    let last = *app
        .state::<HiddenAt>()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !hid_just_now(last, Instant::now()) {
        show_popover(app, Some(icon));
    }
}

/// Whether the window `label` hides when it loses focus: the popover does, unless a next step
/// holds it (`Core::holds_popover`).
pub fn hides_on_blur(label: &str, held: bool) -> bool {
    label == MAIN_WINDOW && !held
}

/// The popover closes when the user clicks anywhere else, unless a next step holds it: the
/// ADE's app takes the focus right after its step shows, and the step must stay in sight.
pub fn hide_on_blur(window: &Window) {
    let app = window.app_handle();
    let held = app
        .try_state::<Arc<Core>>()
        .is_some_and(|core| core.holds_popover());
    if !hides_on_blur(window.label(), held) {
        return;
    }
    #[cfg(target_os = "linux")]
    if should_suppress_linux_blur(window) {
        return;
    }
    hide_now_on_blur(window);
}

fn hide_now_on_blur(window: &Window) {
    let app = window.app_handle();
    let held = app
        .try_state::<Arc<Core>>()
        .is_some_and(|core| core.holds_popover());
    if !hides_on_blur(window.label(), held) || !window.is_visible().unwrap_or(false) {
        return;
    }
    #[cfg(target_os = "linux")]
    if let Some(guard) = app.try_state::<LinuxBlurGuard>() {
        guard.lock().on_hide();
    }
    let _ = window.hide();
    *app.state::<HiddenAt>()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

fn item(app: &AppHandle, id: String, text: &str) -> tauri::Result<MenuItem<tauri::Wry>> {
    MenuItem::with_id(app, id, text, true, None::<&str>)
}

fn build_menu(app: &AppHandle, rows: &[TrayRow]) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::new(app)?;
    for r in rows {
        let sub = Submenu::with_id(app, format!("row:{}", r.id), &r.label, true)?;
        match r.action {
            Some(TrayAction::Pause) => {
                sub.append(&item(app, format!("pause:{}", r.id), "Pause")?)?
            }
            Some(TrayAction::Resume) => {
                sub.append(&item(app, format!("resume:{}", r.id), "Resume")?)?
            }
            None => {}
        }
        sub.append(&item(
            app,
            format!("open:{}", r.id),
            &open_label(r.ade, r.connected),
        )?)?;
        menu.append(&sub)?;
    }
    if !rows.is_empty() {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    menu.append(&item(app, "show".into(), "Open InstaADE")?)?;
    menu.append(&item(app, "quit".into(), "Quit")?)?;
    Ok(menu)
}

/// Runs a sandbox action picked in the tray menu: `pause`, `resume` or `open`. A failure shows
/// in the app's error line, as when the popover runs it. An Open that leaves the sandbox with a
/// next step in the ADE it opened (Orca: the host to connect; Paseo: the host to add) calls
/// `show`, which shows the popover with it, without the focus. A step of another ADE on the
/// sandbox is not this Open's, and nor is one the switcher's pick hides. Like any Open, it
/// holds the popover (`Core::open_in_ade`).
pub async fn run_action(core: &Arc<Core>, verb: &str, sandbox: &str, show: impl FnOnce()) {
    // The ADE the Open picks: it names none, so the sandbox's own.
    let ade = core.ade_for(sandbox, None).ok();
    let opened = match verb {
        "pause" => core.pause(sandbox).await.map(|()| false),
        "resume" => core.resume(sandbox).await.map(|()| false),
        "open" => core.open_in_ade(sandbox, None).await.map(|()| true),
        _ => Ok(false),
    };
    let left = || ade.is_some_and(|ade| core.step_in_pick(sandbox, ade));
    if opened == Ok(true) && left() {
        show();
    }
}

pub fn build(app: &AppHandle, core: Arc<Core>) -> tauri::Result<()> {
    let menu = build_menu(app, &[])?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("InstaADE")
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            {
                toggle_popover(tray.app_handle(), rect);
            }
        })
        .on_menu_event(move |app, event| {
            let id = event.id().as_ref().to_string();
            match id.as_str() {
                "show" => show_popover(app, None),
                "quit" => app.exit(0),
                other => {
                    let Some((verb, sandbox)) = other.split_once(':') else {
                        return;
                    };
                    let (verb, sandbox, core, app) = (
                        verb.to_string(),
                        sandbox.to_string(),
                        core.clone(),
                        app.clone(),
                    );
                    tauri::async_runtime::spawn(async move {
                        run_action(&core, &verb, &sandbox, || {
                            let shown = app.clone();
                            // Without the focus: the ADE that just opened keeps it.
                            let _ = app.run_on_main_thread(move || reveal_popover(&shown));
                        })
                        .await;
                    });
                }
            }
        });
    // Template image: macOS tints it for light and dark menu bars.
    #[cfg(target_os = "macos")]
    {
        let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;
        builder = builder.icon(icon).icon_as_template(true);
    }
    // Elsewhere nothing tints it, and the black template would vanish on a dark taskbar.
    #[cfg(not(target_os = "macos"))]
    {
        let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png"))?;
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

/// Rebuilds the menu when the sandbox rows changed.
pub fn update(app: &AppHandle, state: &AppState) {
    let rows = tray_rows(state);
    {
        let memo = app.state::<TrayMemo>();
        let mut last = memo.0.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref() == Some(&rows) {
            return;
        }
        *last = Some(rows.clone());
    }
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    if let Ok(menu) = build_menu(app, &rows) {
        let _ = tray.set_menu(Some(menu));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::view::{AutoSleep, SandboxView};

    fn row(id: &str, state: ViewState) -> SandboxView {
        SandboxView {
            id: id.into(),
            name: format!("box {id}"),
            state,
            size: "4 vCPU / 8 GB".into(),
            connected: true,
            ades: vec![Ade::T3],
            t3_version: None,
            free: false,
            auto_sleep: AutoSleep {
                seconds: None,
                label: "Default".into(),
            },
            run_left_minutes: None,
            cooldown_minutes: None,
            update_pending: false,
            desktop_behind: false,
            role: None,
        }
    }

    #[test]
    fn the_popover_hides_on_blur_unless_a_next_step_holds_it() {
        assert!(hides_on_blur(MAIN_WINDOW, false));
        assert!(!hides_on_blur(MAIN_WINDOW, true));
        assert!(!hides_on_blur("other", false));
    }

    /// A held popover stays on top while the ADE or the browser has the focus, and a step can
    /// show it without the focus (`reveal_popover`). macOS gives the first click on a window
    /// that does not have the focus to the window only, unless its view takes it: without
    /// `acceptFirstMouse`, a click on Sign in to GitHub there did nothing, and the second one
    /// started it.
    #[test]
    fn the_popover_takes_the_first_click_while_another_app_has_the_focus() {
        let conf = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        let app = conf(include_str!("../tauri.conf.json"));
        let popover = app["app"]["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["label"] == MAIN_WINDOW)
            .unwrap();
        assert_eq!(popover["acceptFirstMouse"], true);
        // InstaADE Preview's config is merged into the app's, and keeps its windows.
        let preview = conf(include_str!("../tauri.preview.conf.json"));
        assert!(preview["app"]["windows"].is_null());
    }

    #[test]
    fn one_row_per_sandbox_with_pause_or_resume() {
        let state = AppState {
            sandboxes: vec![
                row("a", ViewState::Running),
                row("b", ViewState::Paused),
                row("c", ViewState::Waking),
            ],
            ..AppState::default()
        };
        let rows = tray_rows(&state);
        assert_eq!(rows[0].label, "\u{25CF} box a");
        assert_eq!(rows[1].label, "\u{25CB} box b");
        assert_eq!(rows[2].label, "\u{25CF} box c");
        assert_eq!(rows[0].action, Some(TrayAction::Pause));
        assert_eq!(rows[1].action, Some(TrayAction::Resume));
        assert_eq!(rows[2].action, None);
    }

    #[test]
    fn the_tray_leaves_out_sandboxes_of_amp_orbs() {
        let mut orb = row("orb", ViewState::Running);
        orb.role = Some(crate::orbs::Role::Orb);
        let mut provider = row("p", ViewState::Running);
        provider.role = Some(crate::orbs::Role::Provider);
        let state = AppState {
            sandboxes: vec![orb, row("a", ViewState::Running), provider],
            ..AppState::default()
        };
        let ids: Vec<String> = tray_rows(&state).into_iter().map(|r| r.id).collect();
        assert_eq!(ids, ["a"]);
    }

    #[test]
    fn open_item_follows_connected() {
        assert_eq!(open_label(Ade::T3, true), "Open in T3 Code");
        assert_eq!(open_label(Ade::T3, false), "Connect to T3 Code");
        let mut r = row("a", ViewState::Running);
        r.connected = false;
        r.ades = vec![];
        let state = AppState {
            sandboxes: vec![r],
            ..AppState::default()
        };
        assert!(!tray_rows(&state)[0].connected);
        assert_eq!(tray_rows(&state)[0].ade, Ade::T3, "the default ADE");
        assert_eq!(row_label("x", ViewState::Stopped), "\u{25CB} x");
    }

    #[test]
    fn open_item_of_a_sandbox_with_several_ades() {
        let mut r = row("a", ViewState::Running);
        // A v0.1.x sandbox connected from here opens T3 as before.
        assert_eq!(open_target(&r), (Ade::T3, true));
        r.connected = false;
        assert_eq!(
            open_target(&r),
            (Ade::T3, false),
            "T3 pairs from here first"
        );
        // A cmux sandbox opens by its link from any computer.
        r.ades = vec![Ade::Cmux, Ade::T3];
        assert_eq!(open_target(&r), (Ade::Cmux, true));
        assert_eq!(open_label(Ade::Cmux, true), "Open in cmux");
    }

    #[test]
    fn a_paradev_sandbox_opens_in_paradev_from_any_computer() {
        // It is marked only once its host runs, and Paradev pairs nothing from here.
        let mut r = row("a", ViewState::Paused);
        r.connected = false;
        r.ades = vec![Ade::Paradev];
        assert_eq!(open_target(&r), (Ade::Paradev, true));
        assert_eq!(open_label(Ade::Paradev, true), "Open in Paradev");
    }

    #[test]
    fn a_herdr_sandbox_opens_in_herdr_from_any_computer() {
        // Herdr pairs nothing: any computer opens it in a terminal.
        let mut r = row("a", ViewState::Paused);
        r.connected = false;
        r.ades = vec![Ade::Herdr];
        assert_eq!(open_target(&r), (Ade::Herdr, true));
        assert_eq!(open_label(Ade::Herdr, true), "Open in Herdr");
    }

    #[test]
    fn an_amp_sandbox_opens_in_amp_from_any_computer() {
        // Like Herdr: any computer opens Amp in a terminal.
        let mut r = row("a", ViewState::Paused);
        r.connected = false;
        r.ades = vec![Ade::Amp];
        assert_eq!(open_target(&r), (Ade::Amp, true));
        assert_eq!(open_label(Ade::Amp, true), "Open in Amp");
    }

    const SCREEN: Bounds = Bounds {
        x: 0.0,
        y: 0.0,
        w: 1440.0,
        h: 900.0,
    };

    #[test]
    fn popover_is_centered_under_the_icon() {
        let icon = Bounds {
            x: 700.0,
            y: 0.0,
            w: 24.0,
            h: 24.0,
        };
        assert_eq!(popover_origin(icon, (360.0, 600.0), SCREEN), (532.0, 28.0));
    }

    #[test]
    fn popover_stays_on_the_icon_screen() {
        let right = Bounds {
            x: 1420.0,
            y: 0.0,
            w: 24.0,
            h: 24.0,
        };
        assert_eq!(popover_origin(right, (360.0, 600.0), SCREEN).0, 1072.0);
        let left = Bounds {
            x: 2.0,
            y: 0.0,
            w: 24.0,
            h: 24.0,
        };
        assert_eq!(popover_origin(left, (360.0, 600.0), SCREEN).0, 8.0);
        let second = Bounds {
            x: 1440.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        };
        let icon = Bounds {
            x: 3340.0,
            y: 0.0,
            w: 24.0,
            h: 24.0,
        };
        assert_eq!(popover_origin(icon, (360.0, 600.0), second).0, 2992.0);
    }

    #[test]
    fn popover_opens_above_an_icon_in_a_bottom_taskbar() {
        let screen = Bounds {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        };
        let icon = Bounds {
            x: 1700.0,
            y: 1040.0,
            w: 24.0,
            h: 40.0,
        };
        assert_eq!(
            popover_origin(icon, (360.0, 600.0), screen),
            (1532.0, 436.0)
        );
        let corner = Bounds { x: 1900.0, ..icon };
        assert_eq!(popover_origin(corner, (360.0, 600.0), screen).0, 1552.0);
        // A second screen below the first: the icon's own screen decides.
        let lower = Bounds {
            y: 1080.0,
            ..screen
        };
        let icon = Bounds { y: 2120.0, ..icon };
        assert_eq!(popover_origin(icon, (360.0, 600.0), lower).1, 1516.0);
    }

    #[test]
    fn without_an_icon_place_the_popover_sits_in_the_work_area_corner() {
        let work = Bounds {
            x: 0.0,
            y: 0.0,
            w: 1280.0,
            h: 752.0,
        };
        assert_eq!(corner_origin((376.0, 609.0), work), (896.0, 135.0));
        let tiny = Bounds { h: 500.0, ..work };
        assert_eq!(corner_origin((376.0, 609.0), tiny).1, 0.0);
    }

    #[test]
    fn without_a_usable_icon_a_mac_popover_sits_under_the_menu_bar_at_the_right() {
        // The work area starts under the menu bar.
        let work = Bounds {
            x: 0.0,
            y: 37.0,
            w: 1512.0,
            h: 908.0,
        };
        assert_eq!(top_corner_origin((360.0, 600.0), work), (1144.0, 41.0));
        // A work area narrower than the popover keeps its left edge on screen.
        let narrow = Bounds { w: 300.0, ..work };
        assert_eq!(top_corner_origin((360.0, 600.0), narrow).0, 0.0);
    }

    #[test]
    fn an_icon_off_every_screen_cannot_place_the_popover() {
        // A Retina screen and a 1x screen to its right, in physical pixels.
        let screens = [
            Bounds {
                x: 0.0,
                y: 0.0,
                w: 2880.0,
                h: 1800.0,
            },
            Bounds {
                x: 1440.0,
                y: 0.0,
                w: 1920.0,
                h: 1080.0,
            },
        ];
        let icon = Bounds {
            x: 2600.0,
            y: 0.0,
            w: 48.0,
            h: 48.0,
        };
        assert!(icon_on_screen(icon, &screens));
        let off = [
            Bounds { x: -60.0, ..icon },
            Bounds { y: -48.0, ..icon },
            Bounds { x: 3400.0, ..icon },
            Bounds { y: 1800.0, ..icon },
        ];
        for icon in off {
            assert!(!icon_on_screen(icon, &screens), "{icon:?}");
        }
        assert!(!icon_on_screen(Bounds { w: 0.0, ..icon }, &screens));
        assert!(!icon_on_screen(icon, &[]));
    }

    #[test]
    fn a_short_screen_keeps_the_popover_top_on_screen() {
        let screen = Bounds {
            x: 0.0,
            y: 0.0,
            w: 1093.0,
            h: 614.0,
        };
        let icon = Bounds {
            x: 900.0,
            y: 578.0,
            w: 24.0,
            h: 36.0,
        };
        assert_eq!(popover_origin(icon, (360.0, 600.0), screen).1, 8.0);
    }

    #[test]
    fn a_short_screen_keeps_the_popover_bottom_on_screen() {
        // A taskbar at the top of a short screen: the popover opens below the icon.
        let screen = Bounds {
            x: 0.0,
            y: 0.0,
            w: 1093.0,
            h: 614.0,
        };
        let icon = Bounds {
            x: 900.0,
            y: 0.0,
            w: 24.0,
            h: 36.0,
        };
        assert_eq!(popover_origin(icon, (360.0, 600.0), screen).1, 8.0);
    }

    #[test]
    fn a_click_right_after_a_blur_does_not_reopen() {
        let now = Instant::now();
        assert!(!hid_just_now(None, now));
        assert!(hid_just_now(Some(now), now + Duration::from_millis(100)));
        assert!(!hid_just_now(Some(now), now + Duration::from_millis(400)));
    }

    #[test]
    fn linux_blur_is_suppressed_during_a_drag_and_restored_after_focus_returns() {
        let mut guard = LinuxBlurState::default();
        let t0 = Instant::now();
        // Normal blur with no drag or popup hides the popover.
        assert!(!guard.should_suppress_blur(t0, false));
        // Starting a drag suppresses the compositor grab's blur, even for long drags.
        // A focus-in event arriving between `begin_drag` and the drag grab's `Focused(false)`
        // (e.g. Mutter's `meta_window_focus` in `meta_window_drag_begin`) must not clear Pending.
        guard.begin_drag(t0);
        guard.on_focus();
        assert!(guard.should_suppress_blur(t0 + Duration::from_millis(10), false));
        assert!(guard.should_suppress_blur(t0 + Duration::from_secs(5), false));
        // Once the drag ends and focus returns, the next blur hides the popover again.
        guard.on_focus();
        assert!(!guard.should_suppress_blur(t0 + Duration::from_secs(6), false));
    }

    #[test]
    fn linux_pending_drag_expires_when_compositor_does_not_blur_on_move() {
        let mut guard = LinuxBlurState::default();
        let t0 = Instant::now();
        guard.begin_drag(t0);
        // Compositors like Niri do not send Focused(false) during interactive move; once the
        // start window elapses, a real focus loss hides the popover.
        assert!(!guard.should_suppress_blur(t0 + DRAG_START_WINDOW, false));
        // An explicit mouseup (`end_drag`) clears a pending drag immediately.
        guard.begin_drag(t0);
        guard.end_drag();
        assert!(!guard.should_suppress_blur(t0 + Duration::from_millis(5), false));
    }

    #[test]
    fn linux_blur_is_suppressed_for_a_gtk_popup_and_hides_on_deactivation_or_grab_release() {
        let mut guard = LinuxBlurState::default();
        let t0 = Instant::now();
        // A GTK popup grab (native <select> or context menu) suppresses blur.
        assert!(guard.should_suppress_blur(t0, true));
        // Clicking another window while the popup is open clears activation and hides.
        assert!(guard.on_deactivated());
        // A second deactivation does not double-hide.
        assert!(!guard.on_deactivated());

        // On compositors that keep unfocused windows Activated (e.g. Niri), the grab-release
        // fallback consumes `popup_suppressed` when focus does not return.
        assert!(guard.should_suppress_blur(t0, true));
        assert!(guard.take_popup_suppressed());
        assert!(!guard.take_popup_suppressed());

        // Picking an option returns focus and clears the suppressed flag so the fallback is a no-op.
        assert!(guard.should_suppress_blur(t0, true));
        guard.on_focus();
        assert!(!guard.take_popup_suppressed());
    }

    #[test]
    fn linux_deactivation_mid_drag_hides_the_popover_and_hide_resets_state() {
        let mut guard = LinuxBlurState::default();
        let t0 = Instant::now();
        // Deactivation when no blur was suppressed does not trigger a duplicate hide.
        assert!(!guard.on_deactivated());
        // Switching windows mid-drag (e.g. Alt+Tab) deactivates the window and hides it.
        guard.begin_drag(t0);
        assert!(guard.should_suppress_blur(t0 + Duration::from_millis(10), false));
        assert!(guard.on_deactivated());
        assert!(!guard.should_suppress_blur(t0 + Duration::from_millis(20), false));

        // Explicit hide (Escape / tray toggle) clears any active drag or popup state.
        guard.begin_drag(t0);
        assert!(guard.should_suppress_blur(t0 + Duration::from_millis(10), false));
        guard.on_hide();
        assert!(!guard.on_deactivated());
        assert!(!guard.should_suppress_blur(t0 + Duration::from_millis(20), false));
    }
}
