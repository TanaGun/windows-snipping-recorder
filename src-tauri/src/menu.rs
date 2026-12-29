//! The capture menu: a small bar at the top of the primary display. It is made once and
//! kept hidden, so that it appears at once.

use std::sync::{
    atomic::{AtomicIsize, Ordering},
    Mutex, PoisonError,
};

use serde::Serialize;
use tauri::{
    ipc::Channel, AppHandle, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        GetForegroundWindow, GetSystemMetrics, SetForegroundWindow, SetWindowDisplayAffinity,
        SM_CXSCREEN, WDA_EXCLUDEFROMCAPTURE,
    },
};

use crate::{
    appearance, capture, recording,
    settings::{Action, SettingsState},
};

pub const LABEL: &str = "capture-menu";
const SIZE: (f64, f64) = (470.0, 70.0);
const TOP: f64 = 12.0;

/// The window that was in front when the menu was opened.
static FRONT: AtomicIsize = AtomicIsize::new(0);
static LISTENER: Mutex<Option<Channel<MenuState>>> = Mutex::new(None);

/// Sent to the menu each time it appears.
#[derive(Clone, Serialize)]
pub struct MenuState {
    recording: bool,
}

pub fn create(app: &AppHandle) -> Result<(), String> {
    let mode = appearance::mode(app);
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("SnipRecord capture menu")
        .initialization_script("window.__SNIP_VIEW__ = 'menu'")
        .inner_size(SIZE.0, SIZE.1)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        // The shadow would add an invisible frame, which takes clicks.
        .shadow(false)
        .visible(false)
        .focused(false)
        .initialization_script(mode.script())
        .theme(Some(mode.window_theme()))
        .background_color(mode.panel())
        .build()
        .map_err(|error| error.to_string())?;
    capture::disable_transitions(&window);
    // It is also hidden before every picture; this keeps it out of recordings.
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: a window of this process.
        unsafe {
            let _ = SetWindowDisplayAffinity(HWND(hwnd.0), WDA_EXCLUDEFROMCAPTURE);
        }
    }
    let menu = window.clone();
    window.on_window_event(move |event| match event {
        // A click elsewhere. Focus that moves inside the menu is not one.
        WindowEvent::Focused(false) if !is_front(&menu) => {
            let _ = menu.hide();
        }
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            let _ = menu.hide();
        }
        _ => {}
    });
    Ok(())
}

fn is_front(window: &WebviewWindow) -> bool {
    // SAFETY: only returns a handle.
    let front = unsafe { GetForegroundWindow() };
    window.hwnd().is_ok_and(|hwnd| hwnd.0 == front.0)
}

/// Hides the menu, if it is open.
pub fn hide(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        if window.is_visible().unwrap_or(false) {
            dismiss(&window);
        }
    }
}

/// Hides the menu and gives the window that was in front its place back.
fn dismiss(window: &WebviewWindow) {
    let had_focus = is_front(window);
    let _ = window.hide();
    let front = FRONT.load(Ordering::SeqCst);
    if had_focus && front != 0 {
        // SAFETY: a stale handle is refused.
        unsafe {
            let _ = SetForegroundWindow(HWND(front as *mut _));
        }
    }
}

/// The shortcut of the menu was pressed while `front` was in front. Call on the main thread.
pub fn toggle(app: &AppHandle, front: isize) {
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        dismiss(&window);
        return;
    }
    // While a picture is taken, or a recording starts or saves, the key does nothing.
    if capture::active() || recording::busy_now() {
        return;
    }
    FRONT.store(front, Ordering::SeqCst);
    if let Some(channel) = LISTENER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        let _ = channel.send(MenuState {
            recording: recording::recording_running(),
        });
    }
    let scale = app
        .primary_monitor()
        .ok()
        .flatten()
        .map_or(1.0, |monitor| monitor.scale_factor());
    // SAFETY: only returns a value.
    let screen = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let left = (f64::from(screen) - SIZE.0 * scale) / 2.0;
    let position = PhysicalPosition::new(left.round() as i32, (TOP * scale).round() as i32);
    let _ = window.set_position(position);
    // Again, because the window may have come from a display with another scale.
    let _ = window.set_size(LogicalSize::new(SIZE.0, SIZE.1));
    let _ = window.show();
    let _ = window.set_focus();
}

#[tauri::command]
pub fn menu_listen(channel: Channel<MenuState>) {
    *LISTENER.lock().unwrap_or_else(PoisonError::into_inner) = Some(channel);
}

/// A choice in the menu; `None` only closes it.
#[tauri::command]
pub fn menu_choose(window: WebviewWindow, app: AppHandle, action: Option<Action>) {
    if window.label() != LABEL || !window.is_visible().unwrap_or(false) {
        return;
    }
    dismiss(&window);
    if let Some(action) = action {
        app.state::<SettingsState>()
            .request(action.name(), FRONT.load(Ordering::SeqCst));
    }
}
