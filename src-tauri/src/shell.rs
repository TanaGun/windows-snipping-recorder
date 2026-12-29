//! A hidden window on a thread of its own, for what Windows tells or shows a program: the
//! tray icon and its notifications, locking and unlocking, the end of the Windows session,
//! and a second start of SnipRecord.

use std::{
    sync::{
        atomic::{AtomicBool, AtomicIsize, Ordering},
        mpsc, Mutex, MutexGuard, OnceLock, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

use image::{imageops, RgbaImage};
use tauri::WebviewWindow;
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
        },
        Graphics::Gdi::{CreateBitmap, DeleteObject},
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{
                WTSFreeMemory, WTSQuerySessionInformationW, WTSRegisterSessionNotification,
                WTSSessionInfoEx, NOTIFY_FOR_THIS_SESSION, WTSINFOEXW, WTS_CURRENT_SERVER_HANDLE,
                WTS_CURRENT_SESSION,
            },
            Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy},
            Threading::{CreateMutexW, SetProcessShutdownParameters},
        },
        UI::{
            Shell::{
                Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP,
                NIIF_ERROR, NIIF_INFO, NIIF_NOSOUND, NIM_ADD, NIM_DELETE, NIM_MODIFY,
                NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
            },
            WindowsAndMessaging::{
                AllowSetForegroundWindow, AppendMenuW, CreateIconIndirect, CreatePopupMenu,
                CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DispatchMessageW,
                FindWindowW, GetMessageW, GetSystemMetrics, GetWindowThreadProcessId, KillTimer,
                PostMessageW, RegisterClassW, RegisterWindowMessageW, SendMessageTimeoutW,
                SendMessageW, SetForegroundWindow, SetTimer, TrackPopupMenu, HICON, ICONINFO,
                ICON_BIG, ICON_SMALL, MF_SEPARATOR, MF_STRING, MSG, SMTO_NORMAL, SM_CXICON,
                SM_CXSMICON, TPM_NOANIMATION, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
                WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CONTEXTMENU, WM_ENDSESSION,
                WM_LBUTTONDBLCLK, WM_NULL, WM_QUERYENDSESSION, WM_SETICON, WM_TIMER,
                WM_WTSSESSION_CHANGE, WNDCLASSW,
            },
        },
    },
};

use crate::settings::Action;

const CLASS: PCWSTR = w!("com.tanagun.windows-snipping-recorder.shell");
const INSTANCE: PCWSTR = w!("Local\\com.tanagun.windows-snipping-recorder");
const ICON_ID: u32 = 1;
const WM_TRAY: u32 = WM_APP + 1;
const WM_OPEN: u32 = WM_APP + 2;
const WM_REFRESH: u32 = WM_APP + 3;
const WM_SHOW_NOTICE: u32 = WM_APP + 4;
const WM_DISMISS: u32 = WM_APP + 5;
const WM_REMOVE: u32 = WM_APP + 6;
const NIN_SELECT: u32 = 0x400;
const NIN_KEYSELECT: u32 = 0x401;
const WTS_SESSION_LOCK: usize = 7;
const WTS_SESSION_UNLOCK: usize = 8;
const NOTICE_TIMER: usize = 1;
/// A notification younger than this may still be on the screen.
const NOTICE_SHOWN: Duration = Duration::from_secs(30);
/// Time for the tray menu and the list of hidden icons to close.
const MENU_CLOSE: Duration = Duration::from_millis(400);
const BRIEF_NOTICE_MS: u32 = 4000;
/// The age of a brief notification that is off the screen for certain.
const NOTICE_GONE: Duration = Duration::from_millis(3900);

/// What the user or Windows asks of the app.
#[derive(Debug, Clone, Copy)]
pub enum Request {
    Open,
    Settings,
    History,
    Act(Action),
    Quit,
    /// Windows is about to end the session; the answer must not come before all is saved.
    EndSession,
}

/// What the tray icon shows while a recording runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Indicator {
    pub microphone: bool,
    pub paused: bool,
}

#[derive(Clone)]
struct Notice {
    text: String,
    failure: bool,
    /// Taken away again after a few seconds.
    brief: bool,
}

#[derive(Default)]
struct Shared {
    recording: Option<Indicator>,
    notice: Option<Notice>,
    noticed: Option<Instant>,
    /// `None` if Windows does not tell.
    session: Option<Session>,
}

/// What Windows last told about locking.
#[derive(Debug, Clone, Copy)]
pub struct Session {
    pub locked: bool,
    /// Since when it is as it is.
    pub since: Instant,
    /// The last lock, also if the PC has been unlocked again.
    pub last_lock: Option<Instant>,
}

type Handler = Box<dyn Fn(Request) + Send + Sync>;

static HANDLER: OnceLock<Handler> = OnceLock::new();
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static ICON_SHOWN: AtomicBool = AtomicBool::new(false);
static SHARED: Mutex<Shared> = Mutex::new(Shared {
    recording: None,
    notice: None,
    noticed: None,
    session: None,
});

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn window() -> Option<HWND> {
    let handle = WINDOW.load(Ordering::SeqCst);
    (handle != 0).then_some(HWND(handle as *mut _))
}

fn post(message: u32) {
    if let Some(window) = window() {
        // SAFETY: a message without pointers to a window of this process.
        unsafe {
            let _ = PostMessageW(Some(window), message, WPARAM(0), LPARAM(0));
        }
    }
}

/// Sends and waits, but not for ever.
fn send(message: u32) {
    if let Some(window) = window() {
        // SAFETY: as above.
        unsafe {
            SendMessageTimeoutW(
                window,
                message,
                WPARAM(0),
                LPARAM(0),
                SMTO_NORMAL,
                1000,
                None,
            );
        }
    }
}

/// Whether this is the only SnipRecord of the session. If not, the running one is asked to
/// show itself, unless this start should stay in the tray.
pub fn claim_instance(show_other: bool) -> bool {
    // SAFETY: the mutex is kept until the process ends; the window handle is only used in
    // calls that accept a stale one.
    unsafe {
        let Ok(mutex) = CreateMutexW(None, false, INSTANCE) else {
            return true;
        };
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        let _ = CloseHandle(mutex);
        if !show_other {
            return false;
        }
        // The other one may only just have started.
        for _ in 0..50 {
            if let Ok(other) = FindWindowW(CLASS, PCWSTR::null()) {
                let mut process = 0;
                GetWindowThreadProcessId(other, Some(&mut process));
                let _ = AllowSetForegroundWindow(process);
                let _ = PostMessageW(Some(other), WM_OPEN, WPARAM(0), LPARAM(0));
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        false
    }
}

/// Starts the thread. `handler` is called on it.
pub fn start(handler: impl Fn(Request) + Send + Sync + 'static) {
    if HANDLER.set(Box::new(handler)).is_err() {
        return;
    }
    let (ready, started) = mpsc::channel();
    thread::spawn(move || run(ready));
    let _ = started.recv_timeout(Duration::from_secs(5));
}

fn run(ready: mpsc::Sender<()>) {
    // SAFETY: a window and its message loop, both on this thread.
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        // A hidden top-level window: a message-only one is not told about the session end.
        let created = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        );
        let Ok(window) = created else {
            return;
        };
        WINDOW.store(window.0 as isize, Ordering::SeqCst);
        if WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION).is_ok() {
            // If only the state cannot be asked for, changes to it still arrive.
            let locked = query_locked().unwrap_or(false);
            let since = Instant::now();
            shared().session = Some(Session {
                locked,
                since,
                last_lock: locked.then_some(since),
            });
        }
        // Asked before most programs, so that FFmpeg can still be started for saving.
        let _ = SetProcessShutdownParameters(0x3ff, 0);
        add_icon(window);
        let _ = ready.send(());
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
}

fn query_locked() -> Option<bool> {
    let mut buffer = windows::core::PWSTR::null();
    let mut size = 0;
    // SAFETY: Windows allocates the buffer, which holds a `WTSINFOEXW` when the size fits,
    // and it is freed here.
    unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut size,
        )
        .ok()?;
        let info = buffer.0.cast::<WTSINFOEXW>();
        let locked = (size as usize >= size_of::<WTSINFOEXW>() && (*info).Level == 1)
            .then(|| (*info).Data.WTSInfoExLevel1.SessionFlags);
        WTSFreeMemory(buffer.0.cast());
        match locked? {
            0 => Some(true),
            1 => Some(false),
            _ => None,
        }
    }
}

/// Whether the PC is locked. `None` if that cannot be known.
pub fn session() -> Option<Session> {
    shared().session
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..Default::default()
    }
}

fn copy_text(target: &mut [u16], text: &str) {
    let limit = target.len() - 1;
    let mut length = 0;
    for unit in text.encode_utf16().take(limit) {
        target[length] = unit;
        length += 1;
    }
    target[length..].fill(0);
}

fn tooltip(recording: Option<Indicator>) -> &'static str {
    match recording {
        None => "SnipRecord",
        Some(Indicator { paused: true, .. }) => "SnipRecord - recording paused, PC locked",
        Some(Indicator {
            microphone: true, ..
        }) => "SnipRecord - recording, microphone ON",
        Some(_) => "SnipRecord - recording, microphone off",
    }
}

/// The app's icon as drawn for `size` pixels, or else for the next larger size, made smaller.
/// icon.ico holds a PNG of each size.
fn app_icon(size: u32) -> Option<RgbaImage> {
    let file: &[u8] = include_bytes!("../icons/icon.ico");
    let number = |at: usize| Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?));
    let (_, offset, length) = (0..usize::from(*file.get(4)?))
        .filter_map(|index| {
            let entry = 6 + 16 * index;
            // A width of 0 stands for 256.
            let width = match *file.get(entry)? {
                0 => 256,
                width => u32::from(width),
            };
            let (length, offset) = (number(entry + 8)?, number(entry + 12)?);
            Some((width, offset as usize, length as usize))
        })
        .filter(|(width, ..)| *width >= size)
        .min_by_key(|(width, ..)| *width)?;
    let icon = image::load_from_memory(file.get(offset..offset + length)?)
        .ok()?
        .to_rgba8();
    Some(if icon.width() == size {
        icon
    } else {
        imageops::resize(&icon, size, size, imageops::FilterType::Triangle)
    })
}

/// The size of an icon in a title bar or the notification area.
fn small_icon() -> u32 {
    // SAFETY: only returns a value.
    unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32
}

/// Gives the title bar and the taskbar the icons drawn for their sizes. The window uses them
/// until it ends, which is when the app does, so they are never destroyed.
pub fn set_window_icon(window: &WebviewWindow) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    // SAFETY: only returns a value.
    let large = unsafe { GetSystemMetrics(SM_CXICON) }.max(32) as u32;
    for (kind, size) in [(ICON_SMALL, small_icon()), (ICON_BIG, large)] {
        let Some(icon) = app_icon(size).as_ref().and_then(create_icon) else {
            continue;
        };
        // SAFETY: a window of this process.
        unsafe {
            SendMessageW(
                HWND(hwnd.0),
                WM_SETICON,
                Some(WPARAM(kind as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
        }
    }
}

/// The app's icon, with a badge in a white ring while recording: red; with a white centre if
/// the microphone is on; grey while paused.
fn icon_image(size: u32, recording: Option<Indicator>) -> RgbaImage {
    let mut image = app_icon(size)
        .unwrap_or_else(|| RgbaImage::from_pixel(size, size, [93, 97, 104, 255].into()));
    let Some(indicator) = recording else {
        return image;
    };
    let radius = size as f32 * 0.34;
    let ring = (size as f32 / 16.0).max(1.0);
    let centre = size as f32 - radius;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let distance = (x as f32 + 0.5 - centre).hypot(y as f32 + 0.5 - centre);
        if distance <= radius {
            *pixel = if distance > radius - ring {
                [255, 255, 255, 255]
            } else if indicator.paused {
                [150, 150, 160, 255]
            } else if indicator.microphone && distance <= radius * 0.45 {
                [255, 255, 255, 255]
            } else {
                [235, 40, 50, 255]
            }
            .into();
        }
    }
    image
}

fn create_icon(image: &RgbaImage) -> Option<HICON> {
    let (width, height) = (image.width() as i32, image.height() as i32);
    let bgra: Vec<u8> = image
        .pixels()
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
        .collect();
    let mask = vec![0u8; ((width + 15) / 16 * 2 * height) as usize];
    // SAFETY: both buffers have the size the bitmaps are described with; the icon keeps
    // copies, so the bitmaps are deleted here.
    unsafe {
        let color = CreateBitmap(width, height, 1, 32, Some(bgra.as_ptr().cast()));
        let mask = CreateBitmap(width, height, 1, 1, Some(mask.as_ptr().cast()));
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            hbmColor: color,
            hbmMask: mask,
            ..Default::default()
        });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon.ok()
    }
}

/// Adds or updates the icon.
fn set_icon(window: HWND, add: bool) -> bool {
    let recording = shared().recording;
    let icon = create_icon(&icon_image(small_icon(), recording));
    let mut data = icon_data(window);
    data.uFlags = NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = WM_TRAY;
    if let Some(icon) = icon {
        data.uFlags |= NIF_ICON;
        data.hIcon = icon;
    }
    copy_text(&mut data.szTip, tooltip(recording));
    let message = if add { NIM_ADD } else { NIM_MODIFY };
    // SAFETY: `data` is complete for the flags set; the shell copies the icon.
    unsafe {
        let done = Shell_NotifyIconW(message, &data).as_bool();
        if let Some(icon) = icon {
            let _ = DestroyIcon(icon);
        }
        done
    }
}

fn add_icon(window: HWND) {
    let added = set_icon(window, true);
    if added {
        let mut data = icon_data(window);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: as above.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
    }
    ICON_SHOWN.store(added, Ordering::SeqCst);
}

/// The hidden window, as a handle of this program.
pub fn handle() -> isize {
    WINDOW.load(Ordering::SeqCst)
}

/// Without the icon, a hidden window could not be got back.
pub fn has_icon() -> bool {
    ICON_SHOWN.load(Ordering::SeqCst)
}

pub fn set_recording(recording: Option<Indicator>) {
    {
        let mut shared = shared();
        if shared.recording == recording {
            return;
        }
        shared.recording = recording;
    }
    post(WM_REFRESH);
}

/// A Windows notification, without sound, which a recording would pick up.
pub fn notify(text: &str, failure: bool, brief: bool) {
    {
        let mut shared = shared();
        shared.notice = Some(Notice {
            text: text.to_string(),
            failure,
            brief,
        });
        shared.noticed = Some(Instant::now());
    }
    post(WM_SHOW_NOTICE);
}

/// Takes a notification off the screen. True if there may have been one.
pub fn dismiss_notice() -> bool {
    let recent = shared()
        .noticed
        .take()
        .is_some_and(|at| at.elapsed() < NOTICE_SHOWN);
    if recent {
        send(WM_DISMISS);
    }
    recent
}

/// Removes the tray icon, at exit.
pub fn remove_icon() {
    send(WM_REMOVE);
}

fn show_notice(window: HWND, notice: Option<&Notice>) {
    let mut data = icon_data(window);
    data.uFlags = NIF_INFO | NIF_SHOWTIP;
    // An empty text takes the notification away.
    if let Some(notice) = notice {
        copy_text(&mut data.szInfoTitle, "SnipRecord");
        copy_text(&mut data.szInfo, &notice.text);
        data.dwInfoFlags = NIIF_NOSOUND
            | if notice.failure {
                NIIF_ERROR
            } else {
                NIIF_INFO
            };
    }
    // SAFETY: `data` is complete for the flags set.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

fn ask(request: Request) {
    if let Some(handler) = HANDLER.get() {
        handler(request);
    }
}

const MENU: [(&str, Option<Request>); 11] = [
    ("Open SnipRecord", Some(Request::Open)),
    ("", None),
    ("Region", Some(Request::Act(Action::Region))),
    ("Window", Some(Request::Act(Action::Window))),
    ("Full screen", Some(Request::Act(Action::FullScreen))),
    ("Scrolling", Some(Request::Act(Action::Scrolling))),
    ("Start recording", Some(Request::Act(Action::Recording))),
    ("", None),
    ("History", Some(Request::History)),
    ("Settings", Some(Request::Settings)),
    ("Quit", Some(Request::Quit)),
];

fn show_menu(window: HWND, at: POINT) {
    let recording = shared().recording.is_some();
    // SAFETY: the menu lives only within this function, and no lock is held while its own
    // message loop runs.
    let chosen = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        for (index, (label, request)) in MENU.iter().enumerate() {
            let label = match request {
                Some(Request::Act(Action::Recording)) if recording => "Stop recording",
                _ => label,
            };
            let text = windows::core::HSTRING::from(label);
            let _ = match request {
                Some(_) => AppendMenuW(menu, MF_STRING, index + 1, &text),
                None => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
            };
        }
        // Without this, the menu would not close when the user clicks elsewhere.
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_NOANIMATION,
            at.x,
            at.y,
            None,
            window,
            None,
        );
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        chosen.0 as usize
    };
    if let Some(request) = chosen.checked_sub(1).and_then(|index| MENU.get(index)?.1) {
        if matches!(request, Request::Act(_)) {
            thread::sleep(MENU_CLOSE);
        }
        ask(request);
    }
}

/// The running recording reads this a few times a second.
fn session_changed(locked: bool) {
    let mut shared = shared();
    let previous = shared.session;
    if !previous.is_some_and(|session| session.locked == locked) {
        let now = Instant::now();
        shared.session = Some(Session {
            locked,
            since: now,
            last_lock: locked
                .then_some(now)
                .or_else(|| previous.and_then(|session| session.last_lock)),
        });
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Sent to all windows when Explorer starts again, and the icons are gone.
    static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
    let taskbar = *TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
    match message {
        WM_TRAY => match (lparam.0 as u32) & 0xffff {
            WM_CONTEXTMENU => show_menu(
                window,
                POINT {
                    x: i32::from(wparam.0 as u16 as i16),
                    y: i32::from((wparam.0 >> 16) as u16 as i16),
                },
            ),
            NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONDBLCLK => ask(Request::Open),
            _ => {}
        },
        WM_OPEN => ask(Request::Open),
        WM_REFRESH => {
            set_icon(window, false);
        }
        WM_SHOW_NOTICE => {
            let notice = shared().notice.take();
            if let Some(notice) = notice {
                let _ = KillTimer(Some(window), NOTICE_TIMER);
                show_notice(window, Some(&notice));
                if notice.brief {
                    SetTimer(Some(window), NOTICE_TIMER, BRIEF_NOTICE_MS, None);
                }
            }
        }
        WM_TIMER if wparam.0 == NOTICE_TIMER => {
            let _ = KillTimer(Some(window), NOTICE_TIMER);
            show_notice(window, None);
            // Gone before the next picture, which need not wait for it then.
            let mut shared = shared();
            if shared.noticed.is_some_and(|at| at.elapsed() > NOTICE_GONE) {
                shared.noticed = None;
            }
        }
        WM_DISMISS => show_notice(window, None),
        WM_REMOVE => {
            ICON_SHOWN.store(false, Ordering::SeqCst);
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
        }
        WM_WTSSESSION_CHANGE => match wparam.0 {
            WTS_SESSION_LOCK => session_changed(true),
            WTS_SESSION_UNLOCK => session_changed(false),
            _ => {}
        },
        WM_QUERYENDSESSION => {
            if shared().recording.is_some() {
                let _ = ShutdownBlockReasonCreate(window, w!("Saving the recording"));
                // Windows only waits for a program that has a window to show.
                ask(Request::Open);
            }
            return LRESULT(1);
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                ask(Request::EndSession);
            }
            let _ = ShutdownBlockReasonDestroy(window);
            return LRESULT(0);
        }
        _ if message == taskbar => add_icon(window),
        _ => return DefWindowProcW(window, message, wparam, lparam),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tooltip_says_whether_the_microphone_is_on() {
        let on = |microphone, paused| Some(Indicator { microphone, paused });
        assert_eq!(tooltip(None), "SnipRecord");
        assert!(tooltip(on(true, false)).contains("microphone ON"));
        assert!(tooltip(on(false, false)).contains("microphone off"));
        assert!(tooltip(on(true, true)).contains("paused"));
    }

    #[test]
    fn small_icons_keep_the_corners_and_the_dot_apart() {
        for size in [16, 20, 24, 32, 40, 48, 64, 256] {
            let icon = icon_image(size, None);
            assert_eq!(icon.dimensions(), (size, size));
            assert_eq!(icon.get_pixel(0, 0)[3], 0, "transparent outside the tile");
            assert_eq!(white_parts(&icon), 5, "four corners and a dot at {size}");
        }
    }

    /// How many separate areas of nearly white there are.
    fn white_parts(icon: &RgbaImage) -> usize {
        let white = |x: u32, y: u32| icon.get_pixel(x, y).0.iter().all(|&value| value > 200);
        let mut seen = std::collections::HashSet::new();
        let mut parts = 0;
        for (x, y, _) in icon.enumerate_pixels() {
            if !white(x, y) || !seen.insert((x, y)) {
                continue;
            }
            parts += 1;
            let mut next = vec![(x, y)];
            while let Some((x, y)) = next.pop() {
                // Sides only, so that parts that touch at a corner count as apart.
                for (dx, dy) in [(0, 1), (1, 0), (0, -1), (-1, 0)] {
                    let (x, y) = (x.wrapping_add_signed(dx), y.wrapping_add_signed(dy));
                    if x < icon.width() && y < icon.height() && white(x, y) && seen.insert((x, y)) {
                        next.push((x, y));
                    }
                }
            }
        }
        parts
    }

    #[test]
    fn each_state_has_its_own_icon() {
        let states = [
            None,
            Some(Indicator::default()),
            Some(Indicator {
                microphone: true,
                paused: false,
            }),
            Some(Indicator {
                microphone: false,
                paused: true,
            }),
        ];
        let images = states.map(|state| icon_image(16, state).into_raw());
        for (index, image) in images.iter().enumerate() {
            assert!(!images[index + 1..].contains(image), "{index}");
        }
    }

    #[test]
    fn long_text_is_cut_and_terminated() {
        let mut target = [1u16; 4];
        copy_text(&mut target, "abcdef");
        assert_eq!(target, [97, 98, 99, 0]);
        copy_text(&mut target, "a");
        assert_eq!(target, [97, 0, 0, 0]);
    }
}
