use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

use image::{imageops, RgbaImage};
use serde::{Deserialize, Serialize};
use tauri::{
    async_runtime::{channel, spawn_blocking, Receiver, Sender},
    AppHandle, Manager, PhysicalPosition, PhysicalSize, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

use crate::{
    appearance, cache_dir,
    capture::{
        begin_capture, disable_transitions, primary_display_image, save_image, scrolling_image,
        wait_until_gone, Area, CaptureResult, CaptureSession,
    },
    timestamp,
};

const OVERLAY: &str = "region-overlay";
const READY_TIMEOUT: Duration = Duration::from_secs(10);
/// Smallest area for a scrolling capture: room to scroll with a wide overlap.
const SCROLL_MINIMUM: (u32, u32) = (120, 160);

type PixelRect = (u32, u32, u32, u32);

enum OverlayEvent {
    Ready,
    ReadyTimeout,
    Selected(PixelRect),
    Cancelled,
    Failed(String),
}

#[derive(Clone)]
struct Session {
    frame: Arc<RgbaImage>,
    path: PathBuf,
    events: Sender<OverlayEvent>,
    scrolling: bool,
}

/// The active region session. The lock is never held across an await or a window call.
#[derive(Default)]
pub struct RegionState(Mutex<Option<Session>>);

impl RegionState {
    fn lock(&self) -> MutexGuard<'_, Option<Session>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn session(&self) -> Result<Session, String> {
        self.lock()
            .clone()
            .ok_or_else(|| "No region capture is active.".to_string())
    }
}

/// Closes the overlay, clears the state and deletes the frame on every exit path.
struct OverlayCleanup {
    app: AppHandle,
    frame: PathBuf,
}

impl Drop for OverlayCleanup {
    fn drop(&mut self) {
        self.app.state::<RegionState>().lock().take();
        if let Some(overlay) = self.app.get_webview_window(OVERLAY) {
            let _ = overlay.destroy();
        }
        let _ = std::fs::remove_file(&self.frame);
    }
}

/// Convert an overlay rect in CSS pixels to image pixels, clamped to the image.
fn css_rect_to_pixels(
    rect: (f64, f64, f64, f64), // x, y, w, h
    view: (f64, f64),           // innerWidth, innerHeight
    image: (u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let (x, y, width, height) = rect;
    let inputs = [x, y, width, height, view.0, view.1];
    if !inputs.iter().all(|value| value.is_finite()) || view.0 <= 0.0 || view.1 <= 0.0 {
        return None;
    }
    let edge = |css: f64, view: f64, image: u32| {
        (css * (f64::from(image) / view))
            .round()
            .clamp(0.0, f64::from(image)) as u32
    };
    let left = edge(x, view.0, image.0);
    let top = edge(y, view.1, image.1);
    let right = edge(x + width, view.0, image.0);
    let bottom = edge(y + height, view.1, image.1);
    let width = right.checked_sub(left).filter(|width| *width >= 2)?;
    let height = bottom.checked_sub(top).filter(|height| *height >= 2)?;
    Some((left, top, width, height))
}

fn write_frame(app: &AppHandle, frame: &RgbaImage) -> Result<PathBuf, String> {
    let folder = cache_dir(app)?.join("region");
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    remove_files(&folder);
    let path = folder.join(format!("frame-{}.png", timestamp()));
    if let Err(error) = frame.save(&path) {
        let _ = std::fs::remove_file(&path);
        return Err(error.to_string());
    }
    Ok(path)
}

fn remove_files(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let _ = std::fs::remove_file(entry.path());
    }
}

fn open_overlay(
    app: &AppHandle,
    size: (u32, u32),
    events: Sender<OverlayEvent>,
) -> Result<(), String> {
    let mode = appearance::mode(app);
    let overlay = WebviewWindowBuilder::new(app, OVERLAY, WebviewUrl::App("index.html".into()))
        .title("SnipRecord region")
        .initialization_script("window.__SNIP_VIEW__ = 'region'")
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .visible(false)
        .initialization_script(mode.script())
        .theme(Some(mode.window_theme()))
        .background_color(mode.background())
        .build()
        .map_err(|error| format!("Could not open the region overlay: {error}"))?;
    // The screen is captured again right after a scrolling selection.
    disable_transitions(&overlay);
    overlay.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            let _ = events.try_send(OverlayEvent::Cancelled);
        }
    });
    // The builder takes logical units, so physical geometry is applied afterwards.
    overlay
        .set_position(PhysicalPosition::new(0, 0))
        .and_then(|()| overlay.set_size(PhysicalSize::new(size.0, size.1)))
        .map_err(|error| format!("Could not place the region overlay: {error}"))
}

async fn wait_for_selection(
    events: &mut Receiver<OverlayEvent>,
) -> Result<Option<PixelRect>, String> {
    let mut ready = false;
    while let Some(event) = events.recv().await {
        match event {
            OverlayEvent::Ready => ready = true,
            OverlayEvent::ReadyTimeout if !ready => {
                return Err("The region overlay did not become ready in time.".into())
            }
            OverlayEvent::ReadyTimeout => {}
            OverlayEvent::Selected(rect) => return Ok(Some(rect)),
            OverlayEvent::Cancelled => return Ok(None),
            OverlayEvent::Failed(message) => return Err(message),
        }
    }
    Err("The region overlay stopped unexpectedly.".into())
}

struct Selection {
    /// Keeps the main window hidden until dropped.
    capture: CaptureSession,
    frame: Arc<RgbaImage>,
    rect: PixelRect,
    overlay: Option<isize>,
}

/// Let the user drag over a picture of the display. `None` means cancelled.
async fn select_area(
    app: &AppHandle,
    delay_secs: u64,
    scrolling: bool,
) -> Result<Option<Selection>, String> {
    let handle = app.clone();
    // `capture` restores the main window when dropped; it is declared before the
    // overlay cleanup so that it drops after it.
    let (capture, frame, path) = spawn_blocking(move || {
        let capture = begin_capture(&handle, delay_secs)?;
        let frame = primary_display_image()?;
        let path = write_frame(&handle, &frame)?;
        Ok::<_, String>((capture, Arc::new(frame), path))
    })
    .await
    .map_err(|error| error.to_string())??;

    let cleanup = OverlayCleanup {
        app: app.clone(),
        frame: path.clone(),
    };
    let (events, mut received) = channel(8);
    *app.state::<RegionState>().lock() = Some(Session {
        frame: frame.clone(),
        path,
        events: events.clone(),
        scrolling,
    });
    open_overlay(app, frame.dimensions(), events.clone())?;
    thread::spawn(move || {
        thread::sleep(READY_TIMEOUT);
        let _ = events.try_send(OverlayEvent::ReadyTimeout);
    });

    let selection = wait_for_selection(&mut received).await?;
    let overlay = app
        .get_webview_window(OVERLAY)
        .and_then(|overlay| overlay.hwnd().ok())
        .map(|hwnd| hwnd.0 as isize);
    drop(cleanup);
    Ok(selection.map(|rect| Selection {
        capture,
        frame,
        rect,
        overlay,
    }))
}

#[tauri::command]
pub async fn capture_region(
    app: AppHandle,
    delay_secs: u64,
) -> Result<Option<CaptureResult>, String> {
    let Some(selection) = select_area(&app, delay_secs, false).await? else {
        return Ok(None);
    };
    spawn_blocking(move || {
        let Selection {
            capture: _capture,
            frame,
            rect: (x, y, width, height),
            ..
        } = selection;
        let cropped = imageops::crop_imm(&*frame, x, y, width, height).to_image();
        save_image(&app, &cropped).map(Some)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrollResult {
    #[serde(flatten)]
    capture: CaptureResult,
    notices: Vec<String>,
}

#[tauri::command]
pub async fn capture_scrolling(
    app: AppHandle,
    delay_secs: u64,
) -> Result<Option<ScrollResult>, String> {
    let Some(selection) = select_area(&app, delay_secs, true).await? else {
        return Ok(None);
    };
    spawn_blocking(move || {
        let Selection {
            capture: _capture,
            rect: (x, y, width, height),
            overlay,
            ..
        } = selection;
        if let Some(overlay) = overlay {
            wait_until_gone(overlay);
        }
        let (image, notices) = scrolling_image(Area {
            x: x as i32,
            y: y as i32,
            width: width as i32,
            height: height as i32,
        })?;
        Ok(Some(ScrollResult {
            capture: save_image(&app, &image)?,
            notices,
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameInfo {
    path: String,
    width: u32,
    height: u32,
    scrolling: bool,
}

#[tauri::command]
pub fn region_frame_info(state: State<'_, RegionState>) -> Result<FrameInfo, String> {
    let session = state.session()?;
    Ok(FrameInfo {
        path: session.path.to_string_lossy().to_string(),
        width: session.frame.width(),
        height: session.frame.height(),
        scrolling: session.scrolling,
    })
}

#[tauri::command]
pub fn region_overlay_ready(
    window: WebviewWindow,
    state: State<'_, RegionState>,
) -> Result<(), String> {
    if window.label() != OVERLAY {
        return Err("Only the region overlay can report readiness.".into());
    }
    let session = state.session()?;
    let shown = window
        .show()
        .and_then(|()| window.set_focus())
        .map_err(|error| format!("Could not show the region overlay: {error}"));
    let event = match &shown {
        Ok(()) => OverlayEvent::Ready,
        Err(message) => OverlayEvent::Failed(message.clone()),
    };
    let _ = session.events.try_send(event);
    shown
}

#[derive(Deserialize)]
pub struct CssRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// An error leaves the overlay in selection mode.
#[tauri::command]
pub fn complete_region(
    state: State<'_, RegionState>,
    rect: CssRect,
    inner_width: f64,
    inner_height: f64,
) -> Result<(), String> {
    let session = state.session()?;
    let pixels = css_rect_to_pixels(
        (rect.x, rect.y, rect.width, rect.height),
        (inner_width, inner_height),
        session.frame.dimensions(),
    )
    .ok_or_else(|| "Selection is too small. Drag a larger area.".to_string())?;
    if session.scrolling && (pixels.2 < SCROLL_MINIMUM.0 || pixels.3 < SCROLL_MINIMUM.1) {
        return Err(format!(
            "Selection is too small for scrolling. Drag at least {} × {} pixels.",
            SCROLL_MINIMUM.0, SCROLL_MINIMUM.1
        ));
    }
    let _ = session.events.try_send(OverlayEvent::Selected(pixels));
    Ok(())
}

#[tauri::command]
pub fn cancel_region(state: State<'_, RegionState>) -> Result<(), String> {
    let _ = state.session()?.events.try_send(OverlayEvent::Cancelled);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: (f64, f64) = (1280.0, 800.0);
    const IMAGE: (u32, u32) = (1920, 1200);

    #[test]
    fn scales_css_pixels_to_image_pixels() {
        assert_eq!(
            css_rect_to_pixels((100.0, 100.0, 200.0, 100.0), VIEW, IMAGE),
            Some((150, 150, 300, 150))
        );
    }

    #[test]
    fn overflow_is_clamped_on_every_side() {
        let convert = |rect| css_rect_to_pixels(rect, VIEW, IMAGE);
        assert_eq!(
            convert((-50.0, 100.0, 150.0, 100.0)),
            Some((0, 150, 150, 150))
        );
        assert_eq!(
            convert((100.0, -50.0, 100.0, 150.0)),
            Some((150, 0, 150, 150))
        );
        assert_eq!(
            convert((1180.0, 100.0, 500.0, 100.0)),
            Some((1770, 150, 150, 150))
        );
        assert_eq!(
            convert((100.0, 700.0, 100.0, 500.0)),
            Some((150, 1050, 150, 150))
        );
    }

    #[test]
    fn edges_are_rounded_rather_than_sizes() {
        // Edges 0.6 and 3.0 round to 1 and 3; rounding the 2.4 width would differ.
        assert_eq!(
            css_rect_to_pixels((0.4, 0.4, 1.6, 1.6), (100.0, 100.0), (150, 150)),
            Some((1, 1, 2, 2))
        );
    }

    #[test]
    fn invalid_input_gives_none() {
        let rect = (10.0, 10.0, 100.0, 100.0);
        assert_eq!(
            css_rect_to_pixels((10.0, 10.0, 0.5, 100.0), VIEW, IMAGE),
            None
        );
        // The limit is 2 image pixels, not 2 CSS pixels.
        assert_eq!(
            css_rect_to_pixels((10.0, 10.0, 1.0, 100.0), VIEW, IMAGE),
            Some((15, 15, 2, 150))
        );
        assert_eq!(
            css_rect_to_pixels((10.0, 10.0, 100.0, 0.0), VIEW, IMAGE),
            None
        );
        assert_eq!(
            css_rect_to_pixels((2000.0, 10.0, 100.0, 100.0), VIEW, IMAGE),
            None
        );
        assert_eq!(css_rect_to_pixels(rect, (0.0, 800.0), IMAGE), None);
        assert_eq!(css_rect_to_pixels(rect, (1280.0, -1.0), IMAGE), None);
        for bad in [f64::NAN, f64::INFINITY] {
            assert_eq!(
                css_rect_to_pixels((bad, 10.0, 100.0, 100.0), VIEW, IMAGE),
                None
            );
            assert_eq!(
                css_rect_to_pixels((10.0, 10.0, 100.0, bad), VIEW, IMAGE),
                None
            );
            assert_eq!(css_rect_to_pixels(rect, (bad, 800.0), IMAGE), None);
        }
    }

    #[test]
    fn scale_one_is_identity() {
        assert_eq!(
            css_rect_to_pixels((7.0, 8.0, 90.0, 60.0), (800.0, 600.0), (800, 600)),
            Some((7, 8, 90, 60))
        );
    }
}
