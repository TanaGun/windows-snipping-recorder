pub mod audio;
mod capture;
mod recording;
mod region;
mod scroll;

use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use tauri::{AppHandle, Manager, RunEvent};

fn sniprecord_dir(app: &AppHandle, kind: &str) -> Result<PathBuf, String> {
    let base = app
        .path()
        .picture_dir()
        .map_err(|error| error.to_string())
        .or_else(|_| app.path().app_data_dir().map_err(|error| error.to_string()))?;
    let target = base.join("SnipRecord").join(kind);
    std::fs::create_dir_all(&target).map_err(|error| error.to_string())?;
    Ok(target)
}

fn captures_dir(app: &AppHandle) -> Result<PathBuf, String> {
    sniprecord_dir(app, "captures")
}

fn recordings_dir(app: &AppHandle) -> Result<PathBuf, String> {
    sniprecord_dir(app, "recordings")
}

fn cache_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let target = app
        .path()
        .app_cache_dir()
        .map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&target).map_err(|error| error.to_string())?;
    Ok(target)
}

fn timestamp() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .to_string()
}

pub fn run() {
    tauri::Builder::default()
        .manage(region::RegionState::default())
        .setup(|app| {
            // The configured scope only covers Pictures; this also covers the app data
            // fallback. A failure only affects previews, so it does not stop startup.
            if let Err(error) = captures_dir(app.handle()).and_then(|captures| {
                app.asset_protocol_scope()
                    .allow_directory(captures, true)
                    .map_err(|error| error.to_string())
            }) {
                eprintln!("Capture previews may be unavailable: {error}");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            capture::capture_screen,
            capture::capture_window,
            capture::copy_capture_to_clipboard,
            capture::list_capture_windows,
            region::capture_region,
            region::capture_scrolling,
            region::region_frame_info,
            region::region_overlay_ready,
            region::complete_region,
            region::cancel_region,
            recording::start_screen_recording,
            recording::stop_screen_recording,
            recording::recording_running,
            recording::recording_capability
        ])
        .build(tauri::generate_context!())
        .expect("error while building SnipRecord")
        .run(|_app, event| {
            if let RunEvent::Exit = event {
                recording::finalize_on_exit();
            }
        });
}
