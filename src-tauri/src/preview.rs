//! The preview after a capture: a window of its own with the picture and what can be done
//! with it. It is made once and kept hidden, like the capture menu, and it is never in a
//! picture or a recording.

use std::{
    path::Path,
    sync::{
        atomic::{AtomicIsize, Ordering},
        Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::Duration,
};

use serde::Serialize;
use tauri::{
    ipc::Channel, AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use windows::{
    core::HSTRING,
    Win32::{
        Foundation::HWND,
        UI::{
            Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems},
            WindowsAndMessaging::{
                GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible,
                SetForegroundWindow, SetWindowDisplayAffinity, SetWindowPos, HWND_NOTOPMOST,
                HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WDA_EXCLUDEFROMCAPTURE,
            },
        },
    },
};

use crate::{
    capture::{self, SavedPictures},
    captures_dir,
    settings::{on_shell_thread, SettingsState},
    MAIN,
};

pub const LABEL: &str = "preview";
/// Sizes in logical pixels.
const SMALLEST: (f64, f64) = (420.0, 300.0);
const LARGEST: (f64, f64) = (920.0, 720.0);
/// The room around the picture: the margins, and the bar with the buttons.
const AROUND: (f64, f64) = (28.0, 84.0);
const NOTICE_HEIGHT: f64 = 48.0;
/// The page says when the picture is there. If it does not, the window appears anyway.
const READY_TIMEOUT: Duration = Duration::from_millis(1500);

/// The window that was in front when the preview appeared.
static PREVIOUS: AtomicIsize = AtomicIsize::new(0);
/// The window that was in front when the last capture began.
static BEFORE_CAPTURE: AtomicIsize = AtomicIsize::new(0);

/// The picture shown.
#[derive(Clone, Serialize)]
pub struct Shot {
    id: u64,
    path: String,
    width: u32,
    height: u32,
    notices: Vec<String>,
    copied: bool,
}

struct Preview {
    listener: Option<Channel<Option<Shot>>>,
    shot: Option<Shot>,
    /// The window has not appeared yet for `shot`.
    pending: bool,
    last_id: u64,
}

/// Never held across a call to a window.
static PREVIEW: Mutex<Preview> = Mutex::new(Preview {
    listener: None,
    shot: None,
    pending: false,
    last_id: 0,
});

fn state() -> MutexGuard<'static, Preview> {
    PREVIEW.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Preview {
    fn send(&self) {
        if let Some(channel) = &self.listener {
            let _ = channel.send(self.shot.clone());
        }
    }
}

pub fn create(app: &AppHandle) -> Result<(), String> {
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("SnipRecord preview")
        .initialization_script("window.__SNIP_VIEW__ = 'preview'")
        .inner_size(LARGEST.0, LARGEST.1)
        .min_inner_size(SMALLEST.0, SMALLEST.1)
        .visible(false)
        .focused(false)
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
    let handle = app.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            close(&handle);
        }
    });
    Ok(())
}

/// Whether `window` is one of another program that is on the screen.
fn is_foreign(window: HWND) -> bool {
    let mut process = 0;
    // SAFETY: a stale or empty handle is answered with nothing.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        process != 0 && process != std::process::id() && IsWindowVisible(window).as_bool()
    }
}

fn is_front(window: &WebviewWindow) -> bool {
    // SAFETY: only returns a handle.
    let front = unsafe { GetForegroundWindow() };
    window.hwnd().is_ok_and(|hwnd| hwnd.0 == front.0)
}

/// Hides the preview before a picture is taken, and notes what was in front.
pub fn hide(app: &AppHandle) {
    // SAFETY: only returns a handle.
    let front = unsafe { GetForegroundWindow() };
    let had_focus = app
        .get_webview_window(LABEL)
        .is_some_and(|window| is_front(&window));
    let before = if had_focus {
        PREVIOUS.load(Ordering::SeqCst)
    } else if is_foreign(front) {
        front.0 as isize
    } else {
        // A window of SnipRecord, as after the tray menu, stands for the one behind it.
        capture::window_behind().map_or(0, |window| window.0 as isize)
    };
    BEFORE_CAPTURE.store(before, Ordering::SeqCst);
    close(app);
}

/// Hides the preview, lets go of the picture and gives the window that was in front its
/// place back.
fn close(app: &AppHandle) {
    {
        let mut preview = state();
        preview.shot = None;
        preview.pending = false;
        preview.send();
    }
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    let previous = PREVIOUS.load(Ordering::SeqCst);
    // First, so that Windows does not choose another window when this one goes.
    if is_front(&window) && previous != 0 {
        // SAFETY: a stale handle is refused.
        unsafe {
            let _ = SetForegroundWindow(HWND(previous as *mut _));
        }
    }
    let _ = window.hide();
}

/// The inner size in physical pixels for a picture: as large as the picture needs at its
/// own pixels, within the limits and within `room`, what the work area leaves inside the
/// frame. A wide picture is fitted to the width; a tall one scrolls.
fn inner_size(picture: (u32, u32), scale: f64, room: (f64, f64), notices: usize) -> (u32, u32) {
    let (picture_width, picture_height) = (f64::from(picture.0.max(1)), f64::from(picture.1));
    let around = (
        AROUND.0 * scale,
        (AROUND.1 + NOTICE_HEIGHT * notices as f64) * scale,
    );
    let limit = |wanted: f64, smallest: f64, largest: f64, room: f64| {
        wanted
            .max(smallest * scale)
            .min(largest * scale)
            .min(room * 0.9)
    };
    let width = limit(picture_width + around.0, SMALLEST.0, LARGEST.0, room.0);
    let shown = picture_width.min(width - around.0).max(0.0);
    let height = picture_height * shown / picture_width + around.1;
    let height = limit(height, SMALLEST.1, LARGEST.1, room.1);
    (width.round() as u32, height.round() as u32)
}

/// Sizes the window for the picture and centres it in the work area of the primary display.
fn place(app: &AppHandle, window: &WebviewWindow, shot: &Shot) {
    let Ok(Some(monitor)) = app.primary_monitor() else {
        return;
    };
    let area = monitor.work_area();
    let (left, top) = (area.position.x, area.position.y);
    let (width, height) = (area.size.width as i32, area.size.height as i32);
    let _ = window.unminimize();
    let _ = window.unmaximize();
    // Onto that display first, so that the frame has its scale.
    let _ = window.set_position(PhysicalPosition::new(left, top));
    let frame = || match (window.outer_size(), window.inner_size()) {
        (Ok(outer), Ok(inner)) => (
            outer.width.saturating_sub(inner.width) as i32,
            outer.height.saturating_sub(inner.height) as i32,
        ),
        _ => (0, 0),
    };
    let around = frame();
    let inner = inner_size(
        (shot.width, shot.height),
        monitor.scale_factor(),
        (f64::from(width - around.0), f64::from(height - around.1)),
        shot.notices.len(),
    );
    let _ = window.set_size(PhysicalSize::new(inner.0, inner.1));
    let outer = (inner.0 as i32 + around.0, inner.1 as i32 + around.1);
    let _ = window.set_position(PhysicalPosition::new(
        left + (width - outer.0).max(0) / 2,
        top + (height - outer.1).max(0) / 2,
    ));
}

/// Shows the window for picture `id`, unless it has been replaced or hidden meanwhile.
/// Call on the main thread.
fn appear(app: &AppHandle, id: u64) {
    if capture::active() {
        return;
    }
    let shot = {
        let mut preview = state();
        if !preview.pending || preview.shot.as_ref().is_none_or(|shot| shot.id != id) {
            return;
        }
        preview.pending = false;
        preview.shot.clone()
    };
    let (Some(shot), Some(window)) = (shot, app.get_webview_window(LABEL)) else {
        return;
    };
    // SAFETY: only returns a handle.
    let front = unsafe { GetForegroundWindow() };
    let previous = if is_foreign(front) {
        front.0 as isize
    } else {
        BEFORE_CAPTURE.load(Ordering::SeqCst)
    };
    PREVIOUS.store(previous, Ordering::SeqCst);
    place(app, &window, &shot);
    let _ = window.show();
    let _ = window.set_focus();
    // Windows may refuse the focus. The window is then at least on top of the others,
    // without staying there.
    if let Ok(hwnd) = window.hwnd() {
        for order in [HWND_TOPMOST, HWND_NOTOPMOST] {
            // SAFETY: a window of this process.
            unsafe {
                let _ = SetWindowPos(
                    HWND(hwnd.0),
                    Some(order),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
}

/// With the main window in front, its own preview panel is enough.
fn wanted(setting: bool, main_in_front: bool) -> bool {
    setting && !main_in_front
}

/// Asked by the main page after a capture. True if the preview window shows the picture,
/// so that nothing else needs to say that it was taken.
#[tauri::command]
pub fn show_preview(
    app: AppHandle,
    path: String,
    notices: Vec<String>,
    copied: bool,
) -> Result<bool, String> {
    let main_in_front = app
        .get_webview_window(MAIN)
        .is_some_and(|main| is_front(&main));
    let setting = app.state::<SettingsState>().options().show_preview;
    if !wanted(setting, main_in_front) || app.get_webview_window(LABEL).is_none() {
        return Ok(false);
    }
    let checked = app
        .state::<SavedPictures>()
        .checked(Path::new(&path), &captures_dir(&app)?)?;
    let (width, height) = image::image_dimensions(checked).map_err(|error| error.to_string())?;
    let id = {
        let mut preview = state();
        preview.last_id += 1;
        let id = preview.last_id;
        preview.shot = Some(Shot {
            id,
            path,
            width,
            height,
            notices,
            copied,
        });
        preview.pending = true;
        preview.send();
        id
    };
    thread::spawn(move || {
        thread::sleep(READY_TIMEOUT);
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || appear(&handle, id));
    });
    Ok(true)
}

/// The page of the preview asks to be told of each picture.
#[tauri::command]
pub fn preview_listen(channel: Channel<Option<Shot>>) {
    let mut preview = state();
    preview.listener = Some(channel);
    preview.send();
}

/// The picture is in the page.
#[tauri::command]
pub fn preview_ready(window: WebviewWindow, app: AppHandle, id: u64) {
    if window.label() == LABEL {
        appear(&app, id);
    }
}

#[tauri::command]
pub fn close_preview(window: WebviewWindow, app: AppHandle) {
    if window.label() == LABEL {
        close(&app);
    }
}

/// Opens Explorer with the file selected.
#[tauri::command(async)]
pub fn reveal_capture(app: AppHandle, path: String) -> Result<(), String> {
    app.state::<SavedPictures>()
        .checked(Path::new(&path), &captures_dir(&app)?)?;
    let target = HSTRING::from(path.as_str());
    on_shell_thread(move || {
        // SAFETY: the path is terminated, and the list made from it is freed here.
        unsafe {
            let item = ILCreateFromPathW(&target);
            if item.is_null() {
                return Err("Windows could not find the file.".into());
            }
            let opened = SHOpenFolderAndSelectItems(item, None, 0);
            ILFree(Some(item));
            opened.map_err(|error| format!("Windows could not open the folder: {error}"))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: (f64, f64) = (1900.0, 1000.0);

    #[test]
    fn the_window_is_only_wanted_when_the_main_window_is_not_in_front() {
        assert!(wanted(true, false));
        assert!(!wanted(true, true));
        assert!(!wanted(false, false));
        assert!(!wanted(false, true));
    }

    #[test]
    fn a_small_picture_gets_the_smallest_window() {
        assert_eq!(inner_size((40, 30), 1.0, ROOM, 0), (420, 300));
        assert_eq!(inner_size((40, 30), 1.5, (2800.0, 1500.0), 0), (630, 450));
    }

    #[test]
    fn a_medium_picture_fits_at_its_own_pixels() {
        assert_eq!(inner_size((600, 400), 1.0, ROOM, 0), (628, 484));
        assert_eq!(inner_size((600, 400), 1.0, ROOM, 1), (628, 532));
    }

    #[test]
    fn wide_and_tall_pictures_stay_within_the_limits() {
        // Fitted to the width, so the height shrinks with it.
        assert_eq!(inner_size((3840, 1080), 1.0, ROOM, 0), (920, 335));
        assert_eq!(inner_size((800, 30_000), 1.0, ROOM, 0), (828, 720));
        assert_eq!(inner_size((5000, 10), 1.0, ROOM, 0), (920, 300));
    }

    #[test]
    fn a_small_work_area_wins_over_the_limits() {
        let (width, height) = inner_size((1920, 1080), 1.5, (800.0, 500.0), 3);
        assert_eq!((width, height), (720, 450));
    }
}
