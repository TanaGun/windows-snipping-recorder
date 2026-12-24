use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use image::{imageops, RgbaImage};
use serde::Serialize;
use tauri::{AppHandle, Manager, WebviewWindow};
use windows::{
    core::{Error as WinError, Result as WinResult, BOOL},
    Win32::{
        Foundation::{E_FAIL, HWND, LPARAM, RECT},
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
            WindowsAndMessaging::{
                EnumWindows, GetShellWindow, GetSystemMetrics, GetWindowLongW, GetWindowRect,
                GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
                IsWindowVisible, SetForegroundWindow, SetWindowPos, GWL_EXSTYLE, HWND_NOTOPMOST,
                HWND_TOPMOST, PW_RENDERFULLCONTENT, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE,
                SWP_NOMOVE, SWP_NOSIZE, WS_EX_TOPMOST,
            },
        },
    },
};

use crate::{captures_dir, timestamp};

/// Time the compositor needs to drop a hidden or reordered window from the screen.
const COMPOSITOR_WAIT: Duration = Duration::from_millis(250);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureResult {
    pub path: String,
    pub width: i32,
    pub height: i32,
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
fn disable_transitions(window: &WebviewWindow) {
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

/// Hides the main window until dropped, so it always comes back.
struct MainWindowGuard(WebviewWindow);

impl MainWindowGuard {
    fn hide(app: &AppHandle) -> Result<Self, String> {
        let window = app
            .get_webview_window("main")
            .ok_or_else(|| "The main window is unavailable.".to_string())?;
        disable_transitions(&window);
        window.hide().map_err(|error| error.to_string())?;
        let guard = Self(window);
        thread::sleep(COMPOSITOR_WAIT);
        // Wait for a composition pass without the window; on failure the sleep remains.
        unsafe {
            let _ = DwmFlush();
        }
        Ok(guard)
    }
}

impl Drop for MainWindowGuard {
    fn drop(&mut self) {
        let _ = self.0.show();
        let _ = self.0.set_focus();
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

/// Fields drop in declaration order: restore the window, then release the lock.
pub(crate) struct CaptureSession {
    _main: MainWindowGuard,
    _lock: CaptureLock,
}

/// Hide the main window and wait out the requested delay. Blocks the calling thread.
pub(crate) fn begin_capture(app: &AppHandle, delay_secs: u64) -> Result<CaptureSession, String> {
    validate_delay(delay_secs)?;
    let lock = CaptureLock::acquire()?;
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

pub(crate) fn save_image(app: &AppHandle, image: &RgbaImage) -> Result<CaptureResult, String> {
    let path = captures_dir(app)?.join(format!("snip-{}.png", timestamp()));
    image.save(&path).map_err(|error| error.to_string())?;
    Ok(CaptureResult {
        path: path.to_string_lossy().to_string(),
        width: image.width() as i32,
        height: image.height() as i32,
    })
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

#[tauri::command(async)]
pub fn list_capture_windows() -> Result<Vec<CaptureWindow>, String> {
    let mut windows: Vec<CaptureWindow> = Vec::new();
    unsafe {
        EnumWindows(
            Some(collect_window),
            LPARAM((&mut windows as *mut Vec<CaptureWindow>) as isize),
        )
        .map_err(|error| error.to_string())?;
    }
    windows.sort_by_key(|window| window.title.to_lowercase());
    Ok(windows)
}

#[tauri::command(async)]
pub fn capture_screen(app: AppHandle, delay_secs: u64) -> Result<CaptureResult, String> {
    let _session = begin_capture(&app, delay_secs)?;
    save_image(&app, &primary_display_image()?)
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
    let path = checked_capture_path(Path::new(&path), &captures_dir(&app)?)?;
    let decoded = image::open(&path)
        .map_err(|error| error.to_string())?
        .to_rgba8();
    let (width, height) = decoded.dimensions();
    let image_data = arboard::ImageData {
        width: width as usize,
        height: height as usize,
        bytes: std::borrow::Cow::Owned(decoded.into_raw()),
    };
    let mut clipboard = arboard::Clipboard::new().map_err(|error| error.to_string())?;
    clipboard
        .set_image(image_data)
        .map_err(|error| error.to_string())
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
    fn capture_rejects_invalid_dimensions() {
        assert!(capture_pixels(0, 0, 0, 100).is_err());
        assert!(capture_pixels(0, 0, 100, 0).is_err());
    }
}
