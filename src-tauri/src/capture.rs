use std::{
    collections::HashSet,
    ffi::c_void,
    fs::File,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

use arboard::SetExtWindows;
use image::{imageops, ImageFormat, RgbaImage};
use serde::Serialize;
use tauri::{AppHandle, Manager, WebviewWindow};
use windows::{
    core::{Error as WinError, Result as WinResult, BOOL},
    Win32::{
        Foundation::{E_FAIL, HWND, LPARAM, POINT, RECT},
        Graphics::{
            Dwm::{
                DwmFlush, DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CLOAKED,
                DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWINDOWATTRIBUTE,
            },
            Gdi::{
                BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
                GetDIBits, MonitorFromWindow, ReleaseDC, SelectObject, BITMAPINFO,
                BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC,
                MONITOR_DEFAULTTONEAREST, SRCCOPY,
            },
        },
        Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS},
        UI::{
            HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL,
                MOUSEINPUT, VK_ESCAPE,
            },
            WindowsAndMessaging::{
                EnumWindows, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow,
                GetShellWindow, GetSystemMetrics, GetWindowLongW, GetWindowRect,
                GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
                IsWindowVisible, SetCursorPos, SetForegroundWindow, SetWindowPos, ShowWindow,
                WindowFromPoint, GA_ROOT, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST,
                PW_RENDERFULLCONTENT, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNA, WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST,
            },
        },
    },
};

use crate::{
    captures_dir, editing, menu,
    names::{self, Kind, Time},
    preview,
    scroll::{Step, Stitcher},
    settings::{chosen_folder, usable_folder, Folder, SettingsState},
    shell, timestamp,
};

/// Time the compositor needs to drop a hidden or reordered window from the screen.
const COMPOSITOR_WAIT: Duration = Duration::from_millis(250);
/// Time a notification needs to leave the screen.
const NOTICE_WAIT: Duration = Duration::from_millis(700);
/// Larger pictures are not copied to the clipboard.
const MAX_COPY_PIXELS: u64 = 50_000_000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureResult {
    pub path: String,
    pub width: i32,
    pub height: i32,
    /// Why the picture is not in the chosen folder, or not on the clipboard.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// It was copied to the clipboard.
    pub copied: bool,
}

/// The pictures saved since the app started, wherever they went.
#[derive(Default)]
pub struct SavedPictures(Mutex<HashSet<PathBuf>>);

impl SavedPictures {
    /// Some drives cannot give a canonical form; the path as saved then stands for itself.
    fn identity(path: &Path) -> PathBuf {
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
    }

    pub(crate) fn add(&self, path: &Path) {
        // Before the lock: Windows may keep a file waiting.
        let identity = Self::identity(path);
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(identity);
    }

    /// Canonical form of `path`, if it was saved in this session or lies in `captures`.
    pub(crate) fn checked(&self, path: &Path, captures: &Path) -> Result<PathBuf, String> {
        let identity = Self::identity(path);
        let saved = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if saved.contains(&identity) && identity.is_file() {
            return Ok(identity);
        }
        drop(saved);
        checked_capture_path(path, captures)
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureWindow {
    pub handle: isize,
    pub title: String,
    pub width: i32,
    pub height: i32,
}

/// Without this, DWM keeps fading a hidden window out for about 200 ms, long enough to
/// end up in the capture. It stays set, so that showing the window does not fade either.
/// A failure only brings the animation back, so it does not stop the capture.
pub(crate) fn disable_transitions(window: &WebviewWindow) {
    let disabled = BOOL(1);
    let result = window
        .hwnd()
        .map_err(|error| error.to_string())
        .and_then(|hwnd| {
            unsafe {
                DwmSetWindowAttribute(
                    HWND(hwnd.0),
                    DWMWA_TRANSITIONS_FORCEDISABLED,
                    (&disabled as *const BOOL).cast::<c_void>(),
                    std::mem::size_of::<BOOL>() as u32,
                )
            }
            .map_err(|error| error.to_string())
        });
    if let Err(error) = result {
        eprintln!("Captures may include a fading SnipRecord window: {error}");
    }
}

/// Takes the main window off the screen until dropped, and then puts it back as it was. A
/// window that is minimised or in the tray is left alone.
struct MainWindowGuard {
    window: WebviewWindow,
    /// Set if it was hidden here: whether it was in front.
    hidden: Option<bool>,
}

impl MainWindowGuard {
    fn hide(app: &AppHandle) -> Result<Self, String> {
        let window = app
            .get_webview_window("main")
            .ok_or_else(|| "The main window is unavailable.".to_string())?;
        disable_transitions(&window);
        let handle = window.hwnd().map_err(|error| error.to_string())?.0 as isize;
        let hwnd = HWND(handle as *mut c_void);
        // The capture menu, the preview and SnipRecord's own notification must not be in
        // the picture.
        menu::hide(app);
        preview::hide(app);
        if shell::dismiss_notice() {
            thread::sleep(NOTICE_WAIT);
        }
        // Windows calls directly, because showing through Tauri would take the focus.
        // SAFETY: the window of this process.
        let hidden = unsafe {
            (IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool()).then(|| {
                let in_front = GetForegroundWindow() == hwnd;
                let _ = ShowWindow(hwnd, SW_HIDE);
                in_front
            })
        };
        let guard = Self { window, hidden };
        thread::sleep(COMPOSITOR_WAIT);
        // Wait for a composition pass without the windows; on failure the sleep remains.
        unsafe {
            let _ = DwmFlush();
        }
        Ok(guard)
    }
}

impl Drop for MainWindowGuard {
    fn drop(&mut self) {
        let (Some(in_front), Ok(hwnd)) = (self.hidden, self.window.hwnd()) else {
            return;
        };
        if in_front {
            // SAFETY: as above.
            unsafe {
                let _ = ShowWindow(HWND(hwnd.0), SW_SHOWNA);
            }
            // Windows may refuse the foreground; Tauri knows how to ask.
            let _ = self.window.set_focus();
        } else {
            // Where it was among the other windows. `ShowWindow` can put it above them.
            // SAFETY: as above.
            unsafe {
                let _ = SetWindowPos(
                    HWND(hwnd.0),
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_SHOWWINDOW | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
    }
}

static CAPTURE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Only one capture at a time, so that guards cannot restore the window mid-capture.
struct CaptureLock;

impl CaptureLock {
    fn acquire() -> Result<Self, String> {
        if CAPTURE_ACTIVE.swap(true, Ordering::SeqCst) {
            return Err("Another capture is already in progress.".into());
        }
        Ok(Self)
    }
}

impl Drop for CaptureLock {
    fn drop(&mut self) {
        CAPTURE_ACTIVE.store(false, Ordering::SeqCst);
    }
}

/// Whether a picture is being taken.
pub(crate) fn active() -> bool {
    CAPTURE_ACTIVE.load(Ordering::SeqCst)
}

/// Fields drop in declaration order: restore the window, then release the lock.
pub(crate) struct CaptureSession {
    _main: MainWindowGuard,
    _lock: CaptureLock,
}

/// Hide the main window and wait out the requested delay. Blocks the calling thread.
pub(crate) fn begin_capture(app: &AppHandle, delay_secs: u64) -> Result<CaptureSession, String> {
    validate_delay(delay_secs)?;
    let lock = CaptureLock::acquire()?;
    // It would be in the picture, or be hidden with the preview behind it.
    if editing::dialog_open() {
        return Err("Close the Save as window of SnipRecord first.".into());
    }
    // Before anything happens on screen, that the picture can be saved.
    usable_folder(app, Folder::Pictures)?;
    let main = MainWindowGuard::hide(app)?;
    thread::sleep(Duration::from_secs(delay_secs));
    Ok(CaptureSession {
        _main: main,
        _lock: lock,
    })
}

fn validate_delay(delay_secs: u64) -> Result<(), String> {
    match delay_secs {
        0 | 3 | 5 | 10 => Ok(()),
        _ => Err("Delay must be 0, 3, 5 or 10 seconds.".into()),
    }
}

struct ScreenDc(HDC);
impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseDC(None, self.0);
        }
    }
}

struct CompatibleDc(HDC);
impl Drop for CompatibleDc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

struct OwnedBitmap(HBITMAP);
impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}

/// Run `draw` against an off-screen bitmap and return its top-down BGRA pixels.
fn render_pixels(
    width: i32,
    height: i32,
    draw: impl FnOnce(HDC, HDC) -> WinResult<()>,
) -> WinResult<Vec<u8>> {
    if width <= 0 || height <= 0 {
        return Err(WinError::new(E_FAIL, "Capture dimensions must be positive"));
    }
    unsafe {
        let screen = ScreenDc(GetDC(None));
        let memory = CompatibleDc(CreateCompatibleDC(Some(screen.0)));
        let bitmap = OwnedBitmap(CreateCompatibleBitmap(screen.0, width, height));
        if bitmap.0.is_invalid() {
            return Err(WinError::new(
                E_FAIL,
                "Could not allocate the capture bitmap",
            ));
        }
        let old = SelectObject(memory.0, bitmap.0.into());
        let drawn = draw(memory.0, screen.0);
        // GetDIBits requires that the bitmap is not selected into a device context.
        let _ = SelectObject(memory.0, old);
        drawn?;

        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; width as usize * height as usize * 4];
        let lines = GetDIBits(
            memory.0,
            bitmap.0,
            0,
            height as u32,
            Some(bgra.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        if lines == 0 {
            return Err(WinError::new(E_FAIL, "Could not read the captured pixels"));
        }
        Ok(bgra)
    }
}

fn capture_pixels(x: i32, y: i32, width: i32, height: i32) -> WinResult<Vec<u8>> {
    render_pixels(width, height, |memory, screen| unsafe {
        BitBlt(
            memory,
            0,
            0,
            width,
            height,
            Some(screen),
            x,
            y,
            SRCCOPY | CAPTUREBLT,
        )
    })
}

/// GDI leaves alpha undefined, so every pixel is made opaque.
fn bgra_to_rgba(mut pixels: Vec<u8>) -> Vec<u8> {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    pixels
}

fn to_image(bgra: Vec<u8>, width: i32, height: i32) -> Result<RgbaImage, String> {
    RgbaImage::from_raw(width as u32, height as u32, bgra_to_rgba(bgra))
        .ok_or_else(|| "Failed to convert captured pixels".to_string())
}

pub(crate) fn primary_display_image() -> Result<RgbaImage, String> {
    let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let bgra = capture_pixels(0, 0, width, height).map_err(|error| error.to_string())?;
    to_image(bgra, width, height)
}

/// Copies `image` unless it is too large. The error says why it was not copied.
fn copy_picture(image: &RgbaImage) -> Result<(), String> {
    let (width, height) = image.dimensions();
    check_copy_size(width, height)?;
    set_clipboard(
        width,
        height,
        std::borrow::Cow::Borrowed(image.as_raw()),
        true,
    )
}

fn check_copy_size(width: u32, height: u32) -> Result<(), String> {
    if u64::from(width) * u64::from(height) > MAX_COPY_PIXELS {
        return Err("it has more than 50 million pixels".into());
    }
    Ok(())
}

/// `local` keeps the picture out of the cloud clipboard, which Windows may sync.
pub(crate) fn set_clipboard(
    width: u32,
    height: u32,
    bytes: std::borrow::Cow<'_, [u8]>,
    local: bool,
) -> Result<(), String> {
    let image_data = arboard::ImageData {
        width: width as usize,
        height: height as usize,
        bytes,
    };
    let mut clipboard = arboard::Clipboard::new().map_err(|error| error.to_string())?;
    let set = clipboard.set();
    let set = if local { set.exclude_from_cloud() } else { set };
    set.image(image_data).map_err(|error| error.to_string())
}

pub(crate) fn save_image(app: &AppHandle, image: &RgbaImage) -> Result<CaptureResult, String> {
    let options = app.state::<SettingsState>().options();
    let stem = options
        .name_format
        .stem(Kind::Picture, Time::now(), &timestamp());
    let (path, mut notice) = write_picture(
        image,
        chosen_folder(app, Folder::Pictures).as_deref(),
        || captures_dir(app),
        &format!("{stem}.png"),
    )?;
    let mut copied = false;
    if options.auto_copy {
        match copy_picture(image) {
            Ok(()) => copied = true,
            Err(error) => {
                let failure = format!("The picture was saved but not copied: {error}.");
                notice = Some(match notice {
                    Some(other) => format!("{other}\n{failure}"),
                    None => failure,
                });
            }
        }
    }
    app.state::<SavedPictures>().add(&path);
    // A failure only affects the preview.
    if let Err(error) = app.asset_protocol_scope().allow_file(&path) {
        eprintln!("The preview may be unavailable: {error}");
    }
    Ok(CaptureResult {
        path: path.to_string_lossy().to_string(),
        width: image.width() as i32,
        height: image.height() as i32,
        notice,
        copied,
    })
}

/// Saves into the chosen folder, or else into the default one with a notice that says so.
fn write_picture(
    image: &RgbaImage,
    chosen: Option<&Path>,
    default: impl FnOnce() -> Result<PathBuf, String>,
    name: &str,
) -> Result<(PathBuf, Option<String>), String> {
    // Encoded first and written by `write_png`, because `image.save` ignores an error of
    // the last write, as from a full disk or a removed drive.
    let mut png = Cursor::new(Vec::new());
    image
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    write_png(png.get_ref(), chosen, default, name)
}

pub(crate) fn write_png(
    png: &[u8],
    chosen: Option<&Path>,
    default: impl FnOnce() -> Result<PathBuf, String>,
    name: &str,
) -> Result<(PathBuf, Option<String>), String> {
    let write = |folder: &Path| {
        // A new file each time: a picture already there is never replaced.
        let mut attempt = 1;
        let (path, mut file) = loop {
            let path = folder.join(names::numbered(name, attempt));
            match File::options().write(true).create_new(true).open(&path) {
                Ok(file) => break (path, file),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => attempt += 1,
                Err(error) => return Err(error.to_string()),
            }
        };
        match file.write_all(png).and_then(|()| file.sync_all()) {
            Ok(()) => Ok(path),
            Err(error) => {
                // Never leave half a picture behind.
                drop(file);
                let _ = std::fs::remove_file(&path);
                Err(error.to_string())
            }
        }
    };
    let Some(chosen) = chosen else {
        return Ok((write(&default()?)?, None));
    };
    let failure = match write(chosen) {
        Ok(path) => return Ok((path, None)),
        Err(error) => format!(
            "The picture could not be saved in {}: {error}",
            chosen.display()
        ),
    };
    let path = default()
        .and_then(|folder| write(&folder))
        .map_err(|error| format!("{failure}\nNor in the default folder: {error}"))?;
    let notice = format!("{failure}\nIt was saved in the default folder instead.");
    Ok((path, Some(notice)))
}

fn window_rect(hwnd: HWND) -> Result<RECT, String> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.map_err(|error| error.to_string())?;
    Ok(rect)
}

fn dwm_attribute<T>(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: &mut T) -> WinResult<()> {
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            attribute,
            (value as *mut T).cast::<c_void>(),
            std::mem::size_of::<T>() as u32,
        )
    }
}

/// Window bounds without the invisible resize borders.
fn visible_rect(hwnd: HWND) -> Result<RECT, String> {
    let mut rect = RECT::default();
    match dwm_attribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut rect) {
        Ok(()) => Ok(rect),
        Err(_) => window_rect(hwnd),
    }
}

/// Position of `visible` inside a bitmap of `window`, as x, y, width, height.
fn visible_crop(window: RECT, visible: RECT) -> Option<(u32, u32, u32, u32)> {
    let span = |start: i32, end: i32, from: i32, to: i32| {
        let length = (i64::from(end) - i64::from(start)).max(0);
        let from = (i64::from(from) - i64::from(start)).clamp(0, length);
        let to = (i64::from(to) - i64::from(start)).clamp(0, length);
        (to > from).then(|| (from as u32, (to - from) as u32))
    };
    let (x, width) = span(window.left, window.right, visible.left, visible.right)?;
    let (y, height) = span(window.top, window.bottom, visible.top, visible.bottom)?;
    Some((x, y, width, height))
}

fn is_all_black(rgba: &[u8]) -> bool {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .all(|pixel| pixel[..3] == [0, 0, 0])
}

/// DPI-unaware windows are bitmap-stretched by Windows and print at the wrong size.
fn dpi_differs_from_monitor(hwnd: HWND) -> bool {
    let (mut dpi_x, mut dpi_y) = (0, 0);
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
            && GetDpiForWindow(hwnd) != dpi_x
    }
}

/// The window's own rendering, unaffected by whatever covers it. `None` if unusable.
fn print_window(hwnd: HWND) -> Option<RgbaImage> {
    let full = window_rect(hwnd).ok()?;
    let visible = visible_rect(hwnd).ok()?;
    let width = full.right.checked_sub(full.left)?;
    let height = full.bottom.checked_sub(full.top)?;
    let bgra = render_pixels(width, height, |memory, _| {
        unsafe { PrintWindow(hwnd, memory, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)) }.ok()
    })
    .ok()?;
    let image = to_image(bgra, width, height).ok()?;
    let (x, y, width, height) = visible_crop(full, visible)?;
    let cropped = imageops::crop_imm(&image, x, y, width, height).to_image();
    (!is_all_black(cropped.as_raw())).then_some(cropped)
}

/// Keeps a window above the others until dropped.
struct RaisedWindow {
    hwnd: HWND,
    was_topmost: bool,
}

fn set_z_order(hwnd: HWND, order: HWND) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(order),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

impl RaisedWindow {
    fn new(hwnd: HWND) -> Self {
        let style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
        // Windows may refuse the foreground request (for example after a delay),
        // so the z-order is raised as well.
        set_z_order(hwnd, HWND_TOPMOST);
        thread::sleep(COMPOSITOR_WAIT);
        Self {
            hwnd,
            was_topmost: style & WS_EX_TOPMOST.0 != 0,
        }
    }
}

impl Drop for RaisedWindow {
    fn drop(&mut self) {
        if !self.was_topmost {
            set_z_order(self.hwnd, HWND_NOTOPMOST);
        }
    }
}

fn window_image(hwnd: HWND) -> Result<RgbaImage, String> {
    if unsafe { !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() } {
        return Err("The selected window is no longer open.".into());
    }
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return Err("The selected window is minimised. Restore it and try again.".into());
    }
    if !dpi_differs_from_monitor(hwnd) {
        if let Some(image) = print_window(hwnd) {
            return Ok(image);
        }
    }
    let _raised = RaisedWindow::new(hwnd);
    let rect = visible_rect(hwnd)?;
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let bgra = capture_pixels(rect.left, rect.top, width, height)
        .map_err(|error| format!("Could not capture the selected window: {error}"))?;
    to_image(bgra, width, height)
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    dwm_attribute(hwnd, DWMWA_CLOAKED, &mut cloaked).is_ok() && cloaked != 0
}

unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool()
        || IsIconic(hwnd).as_bool()
        || hwnd == GetShellWindow()
        || is_cloaked(hwnd)
    {
        return BOOL(1);
    }
    let mut process_id = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut process_id));
    if process_id == std::process::id() {
        return BOOL(1);
    }
    let title_length = GetWindowTextLengthW(hwnd);
    if title_length <= 0 {
        return BOOL(1);
    }
    let Ok(rect) = visible_rect(hwnd) else {
        return BOOL(1);
    };
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width < 80 || height < 60 {
        return BOOL(1);
    }
    let mut buffer = vec![0u16; title_length as usize + 1];
    let copied = GetWindowTextW(hwnd, &mut buffer);
    if copied <= 0 {
        return BOOL(1);
    }
    let windows = &mut *(lparam.0 as *mut Vec<CaptureWindow>);
    windows.push(CaptureWindow {
        handle: hwnd.0 as isize,
        title: String::from_utf16_lossy(&buffer[..copied as usize]),
        width,
        height,
    });
    BOOL(1)
}

/// Wait until a destroyed window is no longer on the screen.
pub(crate) fn wait_until_gone(handle: isize) {
    let hwnd = HWND(handle as *mut c_void);
    let started = Instant::now();
    while unsafe { IsWindow(Some(hwnd)) }.as_bool() && started.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(10));
    }
    thread::sleep(COMPOSITOR_WAIT);
    unsafe {
        let _ = DwmFlush();
    }
}

/// Tallest scrolling capture, in pixels.
const MAX_SCROLL_ROWS: u32 = 30_000;
/// Most pixel data a scrolling capture may hold in memory.
const MAX_SCROLL_BYTES: u32 = 256 * 1024 * 1024;
/// One notch of a mouse wheel.
const WHEEL_NOTCH: u32 = 120;
/// How long the area must stay the same before a frame counts as settled.
const SETTLE: Duration = Duration::from_millis(600);
/// The same when confirming that the end is reached, for content that loads late.
const SETTLE_AT_END: Duration = Duration::from_millis(1200);
/// Longest wait for content that never stops changing.
const SETTLE_LIMIT: Duration = Duration::from_secs(3);
/// A blinking caret changes fewer pixels than this; scrolling changes far more.
const CARET_PIXELS: usize = 150;
/// Time for wheel input to reach the window under the pointer before the pointer leaves it.
const WHEEL_DELIVERY: Duration = Duration::from_millis(60);

/// A part of the primary display, in physical pixels.
#[derive(Clone, Copy)]
pub(crate) struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    fn grab(self) -> Result<Vec<u8>, String> {
        capture_pixels(self.x, self.y, self.width, self.height)
            .map(bgra_to_rgba)
            .map_err(|error| format!("The screen could not be captured: {error}"))
    }

    fn centre(self) -> POINT {
        POINT {
            x: self.x + self.width / 2,
            y: self.y + self.height / 2,
        }
    }
}

fn root_window_at(point: POINT) -> HWND {
    unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) }
}

fn cursor_position() -> Result<POINT, String> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.map_err(|error| error.to_string())?;
    Ok(point)
}

fn move_cursor(point: POINT) -> Result<(), String> {
    unsafe { SetCursorPos(point.x, point.y) }
        .map_err(|error| format!("Could not move the pointer: {error}"))
}

/// Puts the pointer back where it was.
struct PointerGuard(POINT);

impl Drop for PointerGuard {
    fn drop(&mut self) {
        let _ = move_cursor(self.0);
    }
}

/// Whether Esc is down, or was pressed since the last call. This reads the key state only,
/// so other programs still receive the key.
fn escape_pressed() -> bool {
    let state = unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) } as u16;
    state & 0x8001 != 0
}

fn process_of(hwnd: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
    process
}

fn overlaps(area: Area, rect: RECT) -> bool {
    rect.left < area.x + area.width
        && rect.right > area.x
        && rect.top < area.y + area.height
        && rect.bottom > area.y
}

/// The conditions under which wheel input may be sent.
struct Watch {
    target: HWND,
    area: Area,
    /// Where the wheel input is sent.
    hover: POINT,
    /// Outside the area, where the pointer waits so that nothing in the area reacts to it.
    rest: POINT,
    /// Where the pointer was last put; anywhere else, the user has moved it.
    pointer: POINT,
}

impl Watch {
    /// The error is the reason to stop.
    fn check(&self) -> Result<(), String> {
        let stop = |reason: &str| Err(format!("{reason} What was captured until then is saved."));
        if escape_pressed() {
            return stop("Stopped with Esc.");
        }
        let pointer = cursor_position()?;
        if pointer.x.abs_diff(self.pointer.x) > 2 || pointer.y.abs_diff(self.pointer.y) > 2 {
            return stop("Stopped because the mouse was moved.");
        }
        if let Some(reason) = self.lost_front() {
            return stop(reason);
        }
        if root_window_at(self.hover) != self.target {
            return stop("Stopped because another window appeared under the pointer.");
        }
        Ok(())
    }

    /// Why the window in front ends the capture, if it does: it belongs to another program,
    /// or to the same one and covers the area. A browser can focus a small window of its own
    /// elsewhere.
    fn lost_front(&self) -> Option<&'static str> {
        let front = unsafe { GetForegroundWindow() };
        // There is no foreground window for a moment while Windows changes it.
        if front.is_invalid() || front == self.target {
            return None;
        }
        if process_of(front) != process_of(self.target) {
            return Some("Stopped because another window came to the front.");
        }
        visible_rect(front)
            .map_or(true, |rect| overlaps(self.area, rect))
            .then_some(
                "Stopped because a pop-up of that program opened over the area, such as a \
                 permission request. Close it first and try again.",
            )
    }

    /// Move the pointer, unless the user has moved it meanwhile.
    fn move_to(&mut self, point: POINT) -> Result<(), String> {
        self.check()?;
        move_cursor(point)?;
        // Windows may keep the pointer inside a screen or a clip rectangle.
        self.pointer = cursor_position()?;
        Ok(())
    }

    fn sleep(&self, duration: Duration) -> Result<(), String> {
        let started = Instant::now();
        loop {
            self.check()?;
            let left = duration.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Ok(());
            }
            thread::sleep(left.min(Duration::from_millis(20)));
        }
    }

    /// The first frame that stayed the same for `quiet`, or the latest at the time limit.
    fn settled_frame(&self, area: Area, quiet: Duration) -> Result<Vec<u8>, String> {
        let started = Instant::now();
        // Smooth scrolling may start a little after the wheel input.
        self.sleep(Duration::from_millis(120))?;
        let mut frame = area.grab()?;
        let mut since = Instant::now();
        while since.elapsed() < quiet && started.elapsed() < SETTLE_LIMIT {
            self.sleep(Duration::from_millis(60))?;
            let next = area.grab()?;
            let changed = frame
                .as_chunks::<4>()
                .0
                .iter()
                .zip(next.as_chunks::<4>().0)
                .filter(|(old, new)| old != new)
                .count();
            if changed > CARET_PIXELS {
                since = Instant::now();
            }
            frame = next;
        }
        self.check()?;
        Ok(frame)
    }

    /// Send a wheel turn towards the end of the content, but only to the chosen window. The
    /// pointer is over it only for this moment, so no hover effect or link bubble is in a
    /// frame. Whole notches are sent one by one, as a wheel does; some programs ignore how large
    /// a single event is.
    fn scroll_down(&mut self, delta: u32) -> Result<(), String> {
        self.move_to(self.hover)?;
        let notch = |units: u32| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    mouseData: (-(units as i32)) as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    ..Default::default()
                },
            },
        };
        let inputs = if delta < WHEEL_NOTCH {
            vec![notch(delta)]
        } else {
            vec![notch(WHEEL_NOTCH); (delta / WHEEL_NOTCH) as usize]
        };
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent as usize != inputs.len() {
            return Err("Windows refused the scroll input.".into());
        }
        self.sleep(WHEEL_DELIVERY)?;
        self.move_to(self.rest)
    }
}

/// A pointer position outside the area, so that nothing in it is highlighted.
fn parking_point(area: Area) -> POINT {
    let (screen_width, screen_height) =
        unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let (x, y) = [
        (area.x - 8, area.y + 4),
        (area.x + area.width + 8, area.y + 4),
        (area.x + 4, area.y - 8),
        (area.x + 4, area.y + area.height + 8),
    ]
    .into_iter()
    .find(|(x, y)| (0..screen_width).contains(x) && (0..screen_height).contains(y))
    .unwrap_or((area.x + 1, area.y + 1));
    POINT { x, y }
}

fn bring_to_front(target: HWND) -> Result<(), String> {
    for _ in 0..10 {
        unsafe {
            let _ = SetForegroundWindow(target);
        }
        thread::sleep(Duration::from_millis(100));
        if unsafe { GetForegroundWindow() } == target {
            return Ok(());
        }
    }
    Err(
        "Windows did not let SnipRecord bring that window to the front. Click it and try again."
            .into(),
    )
}

fn is_covered(area: Area, target: HWND) -> bool {
    (0..5).any(|row| {
        (0..5).any(|column| {
            let point = POINT {
                x: area.x + 2 + (area.width - 5) * column / 4,
                y: area.y + 2 + (area.height - 5) * row / 4,
            };
            root_window_at(point) != target
        })
    })
}

/// What the wheel was last measured to do.
#[derive(Clone, Copy)]
struct Measured {
    delta: u32,
    shift: u32,
}

impl Measured {
    fn expected(self, delta: u32) -> u32 {
        (f64::from(self.shift) * f64::from(delta) / f64::from(self.delta)).round() as u32
    }
}

/// Wheel units for the next step: less than half of the part that scrolls, so that the
/// frames overlap widely.
fn wheel_delta(measured: Option<Measured>, body: u32, height: u32) -> u32 {
    let Some(measured) = measured else {
        return (WHEEL_NOTCH * height / 300).clamp(30, WHEEL_NOTCH);
    };
    let per_delta = f64::from(measured.shift) / f64::from(measured.delta);
    let wanted = ((f64::from(body) * 0.45 / per_delta) as u32).clamp(30, 10 * WHEEL_NOTCH);
    // Whole notches where possible, because some programs ignore fractions.
    if wanted >= WHEEL_NOTCH {
        wanted / WHEEL_NOTCH * WHEEL_NOTCH
    } else {
        wanted
    }
}

/// Turn the wheel and stitch until the content stops moving. Errors are reasons to stop.
fn scroll_and_stitch(
    watch: &mut Watch,
    area: Area,
    stitcher: &mut Stitcher,
    max_rows: u32,
    repeated: &mut bool,
) -> Result<(), String> {
    let height = area.height as u32;
    // Measured from the steps, because the distance of a notch differs between programs.
    let mut measured: Option<Measured> = None;
    let mut unmoved = 0;
    let mut tried_centre = false;
    // The distance of the last step, if it was shorter than the same input moved before.
    let mut short: Option<u32> = None;
    loop {
        let delta = wheel_delta(measured, stitcher.body_height(), height);
        let expected = measured.map(|measured| measured.expected(delta));
        watch.scroll_down(delta)?;
        let quiet = if unmoved == 0 { SETTLE } else { SETTLE_AT_END };
        let mut step = stitcher.push(watch.settled_frame(area, quiet)?, expected);
        if step == Step::NoMatch {
            // It may have been caught while still loading or moving.
            step = stitcher.push(watch.settled_frame(area, SETTLE_AT_END)?, expected);
        }
        match step {
            Step::Moved { shift, guessed } => {
                unmoved = 0;
                *repeated |= guessed;
                // A shorter step with the same input is the end of the content, which says
                // nothing about the wheel. Two of the same length are not the end: the
                // measurement was too long, as after a first step that moved extra far.
                let shorter = measured.is_some_and(|measured| measured.delta == delta)
                    && expected.is_some_and(|expected| shift * 5 < expected * 4);
                let again = short.is_some_and(|short| short.abs_diff(shift) * 25 <= shift);
                if !guessed && (!shorter || again) {
                    measured = Some(Measured { delta, shift });
                }
                short = (shorter && !again).then_some(shift);
            }
            Step::Unchanged => {
                unmoved += 1;
                if unmoved < 2 {
                    continue;
                }
                // The corner may be outside the part that scrolls; the centre is tried once.
                if stitcher.rows() > height || tried_centre {
                    return Ok(());
                }
                tried_centre = true;
                unmoved = 0;
                watch.hover = area.centre();
            }
            Step::NoMatch => {
                return Err(
                    "Stopped early: the next part could not be matched reliably \
                            (animated, changing or repeating content). Only the certain part \
                            is saved. If a pop-up covers the page, close it first and try again."
                        .into(),
                );
            }
            Step::Full if max_rows == MAX_SCROLL_ROWS => {
                return Err("Reached the height limit of 30,000 px. The content may go on.".into());
            }
            Step::Full => {
                return Err(format!(
                    "Reached the memory limit at {max_rows} px of height. The content may go on."
                ));
            }
        }
    }
}

/// Scroll the window under `area` downwards and stitch what passes by into one image.
/// The second value lists what the user should know about the result.
pub(crate) fn scrolling_image(area: Area) -> Result<(RgbaImage, Vec<String>), String> {
    let target = root_window_at(area.centre());
    if target.is_invalid() {
        return Err("There is no window under the selected area.".into());
    }
    let _pointer = PointerGuard(cursor_position()?);
    bring_to_front(target)?;
    let rest = parking_point(area);
    move_cursor(rest)?;
    escape_pressed(); // Forget an earlier press.

    // Frames are taken while the pointer is outside, the first after the window settled.
    let started = Instant::now();
    thread::sleep(COMPOSITOR_WAIT);
    let mut first = area.grab()?;
    loop {
        thread::sleep(SETTLE);
        let next = area.grab()?;
        let same = next == first;
        first = next;
        if same || started.elapsed() > SETTLE_LIMIT {
            break;
        }
    }

    // Near a corner, the pointer is unlikely to be over an inner part that scrolls by itself.
    let corner = POINT {
        x: area.x + 6,
        y: area.y + 6,
    };
    let hover = if root_window_at(corner) == target {
        corner
    } else {
        area.centre()
    };

    let (width, height) = (area.width as u32, area.height as u32);
    let max_rows = MAX_SCROLL_ROWS.min(MAX_SCROLL_BYTES / (width * 4));
    let mut stitcher = Stitcher::new(width, height, first, max_rows);
    let mut notices = Vec::new();
    let mut watch = Watch {
        target,
        area,
        hover,
        rest,
        pointer: cursor_position()?,
    };
    if is_covered(area, target) {
        notices.push("Another window covers part of the area, so it is in the picture.".into());
    }
    let mut repeated = false;
    let outcome = scroll_and_stitch(&mut watch, area, &mut stitcher, max_rows, &mut repeated);
    if repeated {
        notices.push(
            "Parts of this content repeat exactly. Please check that nothing is missing or \
             doubled there."
                .into(),
        );
    }
    match outcome {
        Err(reason) => notices.push(reason),
        Ok(()) if stitcher.rows() == height => {
            notices.push(
                "The content did not scroll, so only the selected area is saved. Close any \
                 pop-up on the page first, then drag over the part that scrolls."
                    .into(),
            );
        }
        Ok(()) => {}
    }

    let (width, height, pixels) = stitcher.finish();
    let image = RgbaImage::from_raw(width, height, pixels)
        .ok_or_else(|| "Failed to assemble the captured image".to_string())?;
    Ok((image, notices))
}

/// Top of the z-order first.
fn all_windows() -> Result<Vec<CaptureWindow>, String> {
    let mut windows: Vec<CaptureWindow> = Vec::new();
    unsafe {
        EnumWindows(
            Some(collect_window),
            LPARAM((&mut windows as *mut Vec<CaptureWindow>) as isize),
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(windows)
}

#[tauri::command(async)]
pub fn list_capture_windows() -> Result<Vec<CaptureWindow>, String> {
    let mut windows = all_windows()?;
    windows.sort_by_key(|window| window.title.to_lowercase());
    Ok(windows)
}

#[tauri::command(async)]
pub fn capture_screen(app: AppHandle, delay_secs: u64) -> Result<CaptureResult, String> {
    let _session = begin_capture(&app, delay_secs)?;
    save_image(&app, &primary_display_image()?)
}

/// The first ordinary window of another program, from the top of the z-order down.
pub(crate) fn window_behind() -> Option<HWND> {
    all_windows()
        .ok()?
        .iter()
        .map(|window| HWND(window.handle as *mut c_void))
        .find(|&hwnd| {
            let style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
            style & (WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0) == 0
        })
}

/// The window a shortcut means: the one that was in front, or the one behind SnipRecord
/// if that was SnipRecord itself.
fn front_window(front: HWND) -> Result<HWND, String> {
    let none = || "There is no window in front to capture. Click one and try again.".to_string();
    if front.is_invalid() {
        return Err(none());
    }
    if process_of(front) == std::process::id() {
        return window_behind().ok_or_else(none);
    }
    let mut class = [0u16; 64];
    let length = unsafe { GetClassNameW(front, &mut class) }.max(0) as usize;
    match String::from_utf16_lossy(&class[..length]).as_str() {
        // The desktop and the taskbar.
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" => Err(none()),
        _ => Ok(front),
    }
}

#[tauri::command(async)]
pub fn capture_front_window(
    app: AppHandle,
    handle: isize,
    delay_secs: u64,
) -> Result<CaptureResult, String> {
    let target = front_window(HWND(handle as *mut c_void))?;
    capture_window(app, target.0 as isize, delay_secs)
}

#[tauri::command(async)]
pub fn capture_window(
    app: AppHandle,
    handle: isize,
    delay_secs: u64,
) -> Result<CaptureResult, String> {
    let _session = begin_capture(&app, delay_secs)?;
    save_image(&app, &window_image(HWND(handle as *mut c_void))?)
}

/// Canonical form of `path`, if it is an existing PNG file inside `captures`.
fn checked_capture_path(path: &Path, captures: &Path) -> Result<PathBuf, String> {
    let refused = || "Only PNG files in the captures folder can be copied.".to_string();
    let path = path.canonicalize().map_err(|_| refused())?;
    let captures = captures.canonicalize().map_err(|_| refused())?;
    let is_png = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"));
    if !is_png || !path.is_file() || !path.starts_with(&captures) {
        return Err(refused());
    }
    Ok(path)
}

#[tauri::command(async)]
pub fn copy_capture_to_clipboard(app: AppHandle, path: String) -> Result<(), String> {
    let path = app
        .state::<SavedPictures>()
        .checked(Path::new(&path), &captures_dir(&app)?)?;
    copy_file(&path, || true)
}

/// Puts the picture in `path` on the clipboard, as the Copy buttons do.
/// `wanted` is asked after the file is read, which Windows may keep waiting.
pub(crate) fn copy_file(path: &Path, wanted: impl Fn() -> bool) -> Result<(), String> {
    let decoded = image::open(path)
        .map_err(|error| error.to_string())?
        .to_rgba8();
    if !wanted() {
        return Err("Something else was copied, or asked to be, meanwhile. That is kept.".into());
    }
    let (width, height) = decoded.dimensions();
    let bytes = std::borrow::Cow::Owned(decoded.into_raw());
    set_clipboard(width, height, bytes, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn only_listed_delays_are_accepted() {
        for delay in [0, 3, 5, 10] {
            assert!(validate_delay(delay).is_ok());
        }
        for delay in [1, 2, 4, 11, u64::MAX] {
            assert!(validate_delay(delay).is_err());
        }
    }

    #[test]
    fn conversion_swaps_channels_and_forces_opaque_alpha() {
        assert_eq!(
            bgra_to_rgba(vec![1, 2, 3, 0, 4, 5, 6, 7]),
            vec![3, 2, 1, 255, 6, 5, 4, 255]
        );
    }

    #[test]
    fn only_existing_png_files_inside_captures_are_accepted() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-paths-{}", std::process::id()));
        let captures = root.join("captures");
        let sibling = root.join("captures-other");
        std::fs::create_dir_all(captures.join("folder.png")).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        for file in [
            captures.join("ok.png"),
            captures.join("upper.PNG"),
            captures.join("note.txt"),
            sibling.join("outside.png"),
        ] {
            std::fs::write(file, b"x").unwrap();
        }
        let check = |path: PathBuf| checked_capture_path(&path, &captures);
        assert!(check(captures.join("ok.png")).is_ok());
        assert!(check(captures.join("upper.PNG")).is_ok());
        assert!(check(captures.join("missing.png")).is_err());
        assert!(check(captures.join("note.txt")).is_err());
        assert!(check(captures.join("folder.png")).is_err());
        assert!(check(sibling.join("outside.png")).is_err());
        assert!(check(
            captures
                .join("..")
                .join("captures-other")
                .join("outside.png")
        )
        .is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn a_picture_that_cannot_be_written_goes_to_the_default_folder() {
        let root = scratch("fallback");
        let default = root.join("default");
        let chosen = root.join("เลือก ไว้");
        std::fs::create_dir_all(&default).unwrap();
        std::fs::create_dir_all(&chosen).unwrap();
        let image = RgbaImage::new(2, 2);
        let write = |folder: Option<&Path>, name: &str| {
            write_picture(&image, folder, || Ok(default.clone()), name)
        };
        assert_eq!(
            write(Some(&chosen), "a.png").unwrap(),
            (chosen.join("a.png"), None)
        );
        let (path, notice) = write(Some(&root.join("gone")), "b.png").unwrap();
        assert_eq!(path, default.join("b.png"));
        assert!(path.is_file());
        assert!(notice.unwrap().contains("default folder"));
        let failed = write_picture(&image, Some(&root.join("gone")), || Err("no".into()), "c");
        assert!(failed.unwrap_err().contains("Nor in the default folder"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_pictures_of_this_session_are_accepted_outside_captures() {
        let root = scratch("session");
        let captures = root.join("captures");
        let other = root.join("other");
        std::fs::create_dir_all(&captures).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("taken.png"), b"x").unwrap();
        std::fs::write(other.join("older.png"), b"x").unwrap();
        let saved = SavedPictures::default();
        saved.add(&other.join("taken.png"));
        assert!(saved.checked(&other.join("taken.png"), &captures).is_ok());
        assert!(saved.checked(&other.join("older.png"), &captures).is_err());
        std::fs::remove_file(other.join("taken.png")).unwrap();
        assert!(saved.checked(&other.join("taken.png"), &captures).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_second_picture_with_the_same_name_does_not_replace_the_first() {
        let root = scratch("same-second");
        let image = RgbaImage::new(2, 2);
        let write = || {
            write_picture(&image, None, || Ok(root.clone()), "a 21.04.33.png")
                .unwrap()
                .0
        };
        std::fs::write(root.join("a 21.04.33.png"), b"older").unwrap();
        assert_eq!(write(), root.join("a 21.04.33 (2).png"));
        assert_eq!(write(), root.join("a 21.04.33 (3).png"));
        assert_eq!(
            std::fs::read(root.join("a 21.04.33.png")).unwrap(),
            b"older"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_very_large_pictures_are_not_copied() {
        assert!(check_copy_size(10_000, 5_000).is_ok());
        assert!(check_copy_size(10_000, 5_001).is_err());
        assert!(check_copy_size(u32::MAX, u32::MAX).is_err());
    }

    #[test]
    fn maximised_window_borders_are_cropped() {
        assert_eq!(
            visible_crop(rect(-11, -11, 1931, 1141), rect(0, 0, 1920, 1130)),
            Some((11, 11, 1920, 1130))
        );
    }

    #[test]
    fn crop_offsets_are_clamped_and_never_panic() {
        let window = rect(100, 100, 300, 200);
        assert_eq!(
            visible_crop(window, rect(0, 0, 999, 999)),
            Some((0, 0, 200, 100))
        );
        assert_eq!(visible_crop(window, rect(400, 400, 500, 500)), None);
        assert_eq!(visible_crop(window, rect(200, 150, 150, 120)), None);
        assert_eq!(visible_crop(rect(5, 5, 5, 5), window), None);
        let extreme = rect(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        assert!(visible_crop(extreme, extreme).is_some());
    }

    #[test]
    fn black_frames_are_detected_ignoring_alpha() {
        assert!(is_all_black(&[0, 0, 0, 255, 0, 0, 0, 0]));
        assert!(!is_all_black(&[0, 0, 0, 255, 0, 1, 0, 255]));
    }

    #[test]
    fn only_windows_that_reach_into_the_area_overlap_it() {
        let area = Area {
            x: 100,
            y: 100,
            width: 200,
            height: 200,
        };
        assert!(overlaps(area, rect(0, 0, 101, 101)));
        assert!(overlaps(area, rect(150, 150, 160, 160)));
        assert!(!overlaps(area, rect(0, 0, 100, 400)));
        assert!(!overlaps(area, rect(300, 0, 400, 400)));
        assert!(!overlaps(area, rect(0, 300, 400, 400)));
    }

    #[test]
    fn capture_rejects_invalid_dimensions() {
        assert!(capture_pixels(0, 0, 0, 100).is_err());
        assert!(capture_pixels(0, 0, 100, 0).is_err());
    }
}
