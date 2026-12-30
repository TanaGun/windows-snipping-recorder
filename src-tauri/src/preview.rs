//! The preview after a capture: a window of its own with the picture and what can be done
//! with it. It is made once and kept hidden, like the capture menu, and it is never in a
//! picture or a recording.
//!
//! The page edits the picture. It says here whether there are edits that are not saved, so
//! that nothing drops them: a new capture and Quit have them saved first, and closing asks.

use std::{
    path::Path,
    sync::{
        atomic::{AtomicIsize, AtomicU64, Ordering},
        Condvar, Mutex, MutexGuard, PoisonError,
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
    appearance,
    capture::{self, SavedPictures},
    captures_dir, editing,
    settings::{on_shell_thread, SettingsState},
    shell, MAIN,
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
/// The window is made at least this large for editing, in logical pixels.
const EDITING: (f64, f64) = (760.0, 600.0);
/// The width of a scrollbar with a little to spare, and the height of the two rows of tools.
const SCROLLBAR: f64 = 22.0;
const TOOLS_HEIGHT: f64 = 72.0;
/// The longest wait for the page to save its edits.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(120);
/// Time the next preview has to say how saving went, before a notification does.
const CLAIM_TIME: Duration = Duration::from_secs(2);
/// Time to read that the original still has what was hidden, before Quit goes on.
const QUIT_READING: Duration = Duration::from_secs(6);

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
    /// The editor is wanted at once.
    edit: bool,
}

/// What the page is told.
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Message {
    Shot {
        shot: Option<Shot>,
    },
    /// The close button was pressed while edits are not saved.
    Ask,
    /// Save the edits now, without asking.
    Flush,
    Notice {
        text: String,
    },
}

/// How saving without asking went: what was saved, or why nothing was.
#[derive(Clone)]
pub struct Outcome {
    pub result: Result<String, String>,
    /// Said by a notification: the original still has what was hidden. Short, because
    /// Windows cuts a notification off.
    pub warning: Option<String>,
}

struct Preview {
    listener: Option<Channel<Message>>,
    /// `shot` has edits that are not saved.
    dirty: bool,
    /// The page was asked to save them and has not answered.
    flushing: bool,
    /// The answer, until it has been passed on.
    outcome: Option<Outcome>,
    /// Counts the answers, so that an old one is not told late.
    answers: u64,
    shot: Option<Shot>,
    /// The window has not appeared yet for `shot`.
    pending: bool,
    last_id: u64,
}

/// Never held across a call to a window.
static PREVIEW: Mutex<Preview> = Mutex::new(Preview {
    listener: None,
    dirty: false,
    flushing: false,
    outcome: None,
    answers: 0,
    shot: None,
    pending: false,
    last_id: 0,
});

fn state() -> MutexGuard<'static, Preview> {
    PREVIEW.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Signalled when the page has answered a request to save.
static ANSWERED: Condvar = Condvar::new();

impl Preview {
    fn send(&self) {
        self.tell(Message::Shot {
            shot: self.shot.clone(),
        });
    }

    fn tell(&self, message: Message) {
        if let Some(channel) = &self.listener {
            let _ = channel.send(message);
        }
    }

    fn unsaved(&self) -> bool {
        self.shot.is_some() && self.dirty
    }

    fn release(&mut self) {
        self.shot = None;
        self.pending = false;
        self.dirty = false;
        self.flushing = false;
        self.send();
    }

    /// Asks the page to save its edits, unless it has been asked already.
    fn flush(&mut self) {
        if !self.flushing {
            self.flushing = true;
            self.outcome = None;
            self.pending = false;
            self.tell(Message::Flush);
        }
    }

    /// The page has answered. What was saved is let go of; otherwise the edits stay.
    fn answer(&mut self, outcome: Outcome) -> u64 {
        if outcome.result.is_ok() {
            self.release();
        }
        self.flushing = false;
        self.outcome = Some(outcome);
        self.answers += 1;
        self.answers
    }
}

pub fn create(app: &AppHandle) -> Result<(), String> {
    let mode = appearance::mode(app);
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("SnipRecord preview")
        .initialization_script("window.__SNIP_VIEW__ = 'preview'")
        .inner_size(LARGEST.0, LARGEST.1)
        .min_inner_size(SMALLEST.0, SMALLEST.1)
        .visible(false)
        .focused(false)
        .initialization_script(mode.script())
        // Of the chosen mode, whatever theme Windows has.
        .theme(Some(mode.window_theme()))
        .background_color(mode.background())
        .build()
        .map_err(|error| error.to_string())?;
    shell::set_window_icon(&window);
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
            close_requested(&handle);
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

/// The close button of the window: the page asks first, if something would be lost.
fn close_requested(app: &AppHandle) {
    {
        let preview = state();
        if preview.unsaved() {
            preview.tell(Message::Ask);
            drop(preview);
            present(app);
            return;
        }
    }
    close(app);
}

/// Hides the preview before a picture is taken, and notes what was in front. Unsaved edits
/// are saved by the page meanwhile; the capture does not wait for that.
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
    let unsaved = {
        let mut preview = state();
        let unsaved = preview.unsaved();
        if unsaved {
            preview.flush();
        }
        unsaved
    };
    if unsaved {
        hide_window(app);
    } else {
        close(app);
    }
}

/// Hides the preview and lets go of the picture.
fn close(app: &AppHandle) {
    state().release();
    hide_window(app);
}

/// Hides the window and gives the window that was in front its place back.
fn hide_window(app: &AppHandle) {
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
    raise(&window);
}

/// Shows the window again as it is, with the edits in it.
fn present(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = handle.get_webview_window(LABEL) {
            if !capture::active() {
                let _ = window.unminimize();
                raise(&window);
            }
        }
    });
}

fn raise(window: &WebviewWindow) {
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

/// The picture of preview `id`, if it is still the one held.
pub fn shot_path(id: u64) -> Result<String, String> {
    state()
        .shot
        .as_ref()
        .filter(|shot| shot.id == id)
        .map(|shot| shot.path.clone())
        .ok_or_else(|| "That picture is no longer in the preview.".to_string())
}

/// The size of the picture of preview `id`, which an edited one cannot exceed.
pub fn shot_size(id: u64) -> Result<(u32, u32), String> {
    state()
        .shot
        .as_ref()
        .filter(|shot| shot.id == id)
        .map(|shot| (shot.width, shot.height))
        .ok_or_else(|| "That picture is no longer in the preview.".to_string())
}

/// The page has answered the request to save its edits. Nothing happens if it was not asked.
pub fn flushed(app: &AppHandle, id: u64, outcome: Outcome) {
    let saved = outcome.result.is_ok();
    let answer = {
        let mut preview = state();
        if !preview.flushing || preview.shot.as_ref().is_none_or(|shot| shot.id != id) {
            return;
        }
        preview.answer(outcome)
    };
    // Before anyone waiting goes on to show the next picture.
    if saved {
        hide_window(app);
    }
    ANSWERED.notify_all();
    let app = app.clone();
    thread::spawn(move || tell_if_unclaimed(&app, answer));
}

/// Waits for the page, and takes its answer. `None` if it was not asked or somebody else
/// has passed the answer on.
fn wait_for_answer() -> Option<Outcome> {
    let (mut preview, waited) = ANSWERED
        .wait_timeout_while(state(), FLUSH_TIMEOUT, |preview| preview.flushing)
        .unwrap_or_else(PoisonError::into_inner);
    if waited.timed_out() {
        preview.flushing = false;
        return Some(Outcome {
            result: Err("the editor did not answer".into()),
            warning: None,
        });
    }
    preview.outcome.take()
}

fn failure(reason: &str) -> String {
    format!("Your edits could not be saved: {reason}. They are still in the preview window.")
}

/// After a capture that was cancelled or failed there is no new preview to say it.
fn tell_if_unclaimed(app: &AppHandle, answer: u64) {
    loop {
        while capture::active() {
            thread::sleep(Duration::from_millis(100));
        }
        thread::sleep(CLAIM_TIME);
        if !capture::active() {
            break;
        }
    }
    let outcome = {
        let mut preview = state();
        if preview.answers != answer {
            return;
        }
        preview.outcome.take()
    };
    let Some(outcome) = outcome else {
        return;
    };
    match outcome.result {
        Ok(message) => shell::notify(&outcome.warning.unwrap_or(message), false, false),
        Err(reason) => {
            shell::notify(&failure(&reason), true, false);
            present(app);
        }
    }
}

/// Asked by the main page after a capture, before `show_preview`: how saving the edits of
/// the picture before went, if there were any.
#[tauri::command(async)]
pub fn settle_edits() -> Option<String> {
    wait_for_answer().map(|outcome| outcome.result.unwrap_or_else(|reason| failure(&reason)))
}

/// Ends the app. Unsaved edits are saved first; if that fails, the app stays.
pub fn quit(app: &AppHandle) {
    {
        let mut preview = state();
        if !preview.unsaved() {
            drop(preview);
            app.exit(0);
            return;
        }
        preview.flush();
    }
    let app = app.clone();
    // The page needs the main thread to answer.
    thread::spawn(move || {
        let outcome = wait_for_answer();
        // Whoever took the answer, edits that are still here were not saved.
        if state().unsaved() {
            let reason = match outcome.and_then(|outcome| outcome.result.err()) {
                Some(reason) => reason,
                None => "the preview window says why".into(),
            };
            shell::notify(&failure(&reason), true, false);
            present(&app);
            return;
        }
        if let Some(warning) = outcome.and_then(|outcome| outcome.warning) {
            shell::notify(&warning, false, false);
            thread::sleep(QUIT_READING);
        }
        app.exit(0);
    });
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
    // Edits that could not be saved are not replaced.
    {
        let preview = state();
        if preview.unsaved() {
            // What there is to say about that one must not be lost either.
            let mut text = format!("The new picture was saved as {path}.");
            for notice in &notices {
                text = format!("{text}\n{notice}");
            }
            preview.tell(Message::Notice { text });
            drop(preview);
            present(&app);
            return Ok(true);
        }
    }
    if !wanted(setting, main_in_front) || app.get_webview_window(LABEL).is_none() {
        return Ok(false);
    }
    let checked = app
        .state::<SavedPictures>()
        .checked(Path::new(&path), &captures_dir(&app)?)?;
    let (width, height) = image::image_dimensions(checked).map_err(|error| error.to_string())?;
    CAPTURES_SHOWN.fetch_add(1, Ordering::SeqCst);
    hold(&app, path, (width, height), notices, copied, false);
    Ok(true)
}

/// Gives the page a picture. The window appears once it is there.
fn hold(
    app: &AppHandle,
    path: String,
    size: (u32, u32),
    notices: Vec<String>,
    copied: bool,
    edit: bool,
) {
    let id = {
        let mut preview = state();
        preview.last_id += 1;
        let id = preview.last_id;
        preview.shot = Some(Shot {
            id,
            path,
            width: size.0,
            height: size.1,
            notices,
            copied,
            edit,
        });
        preview.pending = true;
        preview.dirty = false;
        preview.flushing = false;
        preview.send();
        id
    };
    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(READY_TIMEOUT);
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || appear(&handle, id));
    });
}

/// Counts the captures the preview has been given.
static CAPTURES_SHOWN: AtomicU64 = AtomicU64::new(0);

pub fn captures_shown() -> u64 {
    CAPTURES_SHOWN.load(Ordering::SeqCst)
}

/// Shows a picture saved earlier, asked by the history. Unsaved edits of another picture
/// are saved first, as before a new capture. Not for the main thread.
pub fn open_saved(
    app: &AppHandle,
    path: &Path,
    edit: bool,
    wanted: impl Fn() -> bool,
) -> Result<(), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // First, as Windows may keep this waiting, and what follows must be true afterwards.
    let size = image::image_dimensions(path)
        .map_err(|error| format!("{name} cannot be opened: {error}"))?;
    // One at a time, so that an older one cannot finish after a newer one.
    static OPENING: Mutex<()> = Mutex::new(());
    let _opening = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
    if !wanted() {
        return Err("Another picture was asked for or captured meanwhile.".into());
    }
    if app.get_webview_window(LABEL).is_none() {
        return Err("The preview window is unavailable.".into());
    }
    if capture::active() {
        return Err("A picture is being taken. Try again afterwards.".into());
    }
    if editing::dialog_open() {
        return Err("Close the Save as window of SnipRecord first.".into());
    }
    let text = path.to_string_lossy().into_owned();
    let mut notices = Vec::new();
    // Found before the preview is locked, which the main thread needs: Windows may wait.
    let shown = {
        let preview = state();
        preview
            .shot
            .as_ref()
            .filter(|_| preview.unsaved())
            .map(|shot| shot.path.clone())
    };
    let same = shown.filter(|shown| {
        matches!(
            (Path::new(shown).canonicalize(), path.canonicalize()),
            (Ok(one), Ok(other)) if one == other
        )
    });
    let unsaved = {
        let mut preview = state();
        if preview.unsaved() {
            // It is the one being edited: that is shown as it is.
            if same.is_some() && preview.shot.as_ref().map(|shot| &shot.path) == same.as_ref() {
                drop(preview);
                present(app);
                return Ok(());
            }
            preview.flush();
        }
        preview.unsaved()
    };
    if unsaved {
        let outcome = wait_for_answer();
        // Whoever took the answer, edits that are still here were not saved.
        if state().unsaved() {
            let reason = outcome
                .and_then(|outcome| outcome.result.err())
                .unwrap_or_else(|| "the preview window says why".into());
            present(app);
            return Err(failure(&reason));
        }
        notices.extend(outcome.and_then(|outcome| outcome.result.ok()));
    }
    app.asset_protocol_scope()
        .allow_file(path)
        .map_err(|error| format!("{name} cannot be shown: {error}"))?;
    app.state::<SavedPictures>().add(path);
    // Closing the preview gives the history its place back.
    if let Some(main) = app
        .get_webview_window(MAIN)
        .and_then(|main| main.hwnd().ok())
    {
        BEFORE_CAPTURE.store(main.0 as isize, Ordering::SeqCst);
    }
    hold(app, text, size, notices, false, edit);
    Ok(())
}

/// The page of the preview asks to be told of each picture.
#[tauri::command]
pub fn preview_listen(channel: Channel<Message>) {
    let mut preview = state();
    preview.listener = Some(channel);
    // A page that asks has no edits.
    preview.dirty = false;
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

/// Whether the picture has edits that are not saved.
#[tauri::command]
pub fn preview_dirty(window: WebviewWindow, app: AppHandle, id: u64, dirty: bool) {
    if window.label() != LABEL {
        return;
    }
    let flushing = {
        let mut preview = state();
        if preview.shot.as_ref().is_none_or(|shot| shot.id != id) {
            return;
        }
        preview.dirty = dirty;
        preview.flushing
    };
    // Asked to save, and there is nothing to save.
    if flushing && !dirty {
        state().release();
        ANSWERED.notify_all();
        hide_window(&app);
    }
}

/// The page was asked to save and could not.
#[tauri::command]
pub fn preview_flush_failed(window: WebviewWindow, app: AppHandle, id: u64, reason: String) {
    if window.label() == LABEL {
        flushed(
            &app,
            id,
            Outcome {
                result: Err(reason),
                warning: None,
            },
        );
    }
}

/// Makes room for the tools. The window is never made smaller.
#[tauri::command]
pub fn preview_edit(window: WebviewWindow) {
    if window.label() != LABEL || window.is_maximized().unwrap_or(false) {
        return;
    }
    let (Ok(Some(monitor)), Ok(inner), Ok(outer)) = (
        // Where the window is now, which the user may have chosen.
        window.current_monitor(),
        window.inner_size(),
        window.outer_size(),
    ) else {
        return;
    };
    let area = monitor.work_area();
    let frame = (
        outer.width.saturating_sub(inner.width),
        outer.height.saturating_sub(inner.height),
    );
    let grown = |now: u32, wanted: f64, room: u32| {
        let wanted = (wanted * monitor.scale_factor()).min(f64::from(room) * 0.95);
        now.max(wanted.round() as u32)
    };
    // Also room for the picture at its own pixels beside the scrollbar, and for the tools
    // without shrinking it, as far as the limits of the preview go.
    let picture = state().shot.as_ref().map_or(0, |shot| shot.width);
    let beside = f64::from(picture) / monitor.scale_factor() + AROUND.0 + SCROLLBAR;
    let above = f64::from(inner.height) / monitor.scale_factor() + TOOLS_HEIGHT;
    let width = grown(
        inner.width,
        beside.clamp(EDITING.0, LARGEST.0),
        area.size.width - frame.0,
    );
    let height = grown(
        inner.height,
        above.clamp(EDITING.1, LARGEST.1),
        area.size.height - frame.1,
    );
    if (width, height) == (inner.width, inner.height) {
        return;
    }
    let _ = window.set_size(PhysicalSize::new(width, height));
    let left = area.position.x + (area.size.width.saturating_sub(width + frame.0) / 2) as i32;
    let top = area.position.y + (area.size.height.saturating_sub(height + frame.1) / 2) as i32;
    let _ = window.set_position(PhysicalPosition::new(left, top));
}

/// Opens Explorer with the file selected.
#[tauri::command(async)]
pub fn reveal_capture(app: AppHandle, path: String) -> Result<(), String> {
    app.state::<SavedPictures>()
        .checked(Path::new(&path), &captures_dir(&app)?)?;
    reveal(Path::new(&path))
}

/// Opens the folder of `path` with the file selected. Not for the main thread.
pub(crate) fn reveal(path: &Path) -> Result<(), String> {
    let target = HSTRING::from(path.as_os_str());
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

    fn editing() -> Preview {
        Preview {
            listener: None,
            dirty: true,
            flushing: false,
            outcome: None,
            answers: 0,
            shot: Some(Shot {
                id: 1,
                path: "a.png".into(),
                width: 10,
                height: 10,
                notices: Vec::new(),
                copied: false,
                edit: false,
            }),
            pending: false,
            last_id: 1,
        }
    }

    #[test]
    fn edits_that_were_saved_are_let_go_of() {
        let mut preview = editing();
        assert!(preview.unsaved());
        preview.flush();
        assert!(preview.flushing && preview.unsaved());
        preview.answer(Outcome {
            result: Ok("saved".into()),
            warning: None,
        });
        assert!(preview.shot.is_none() && !preview.unsaved() && !preview.flushing);
    }

    #[test]
    fn edits_that_could_not_be_saved_stay() {
        let mut preview = editing();
        preview.flush();
        preview.answer(Outcome {
            result: Err("disk full".into()),
            warning: None,
        });
        assert!(preview.unsaved() && !preview.flushing);
        assert!(failure("disk full").contains("disk full"));
        // And it is asked again the next time.
        preview.flush();
        assert!(preview.flushing && preview.outcome.is_none());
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
