pub mod audio;
mod capture;
mod recording;
mod region;
mod scroll;
mod settings;
mod shortcuts;

use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use tauri::{AppHandle, Manager, RunEvent, WebviewWindow};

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

fn default_recordings_dir(app: &AppHandle) -> Result<PathBuf, String> {
    sniprecord_dir(app, "recordings")
}

/// Where the next recording goes.
fn recordings_dir(app: &AppHandle) -> Result<PathBuf, String> {
    settings::usable_folder(app, settings::Folder::Recordings)
}

/// Sets the title, which the taskbar shows, also while minimised.
#[tauri::command]
fn show_recording_state(window: WebviewWindow, recording: bool) -> Result<(), String> {
    let title = if recording {
        "● Recording - SnipRecord"
    } else {
        "SnipRecord"
    };
    window.set_title(title).map_err(|error| error.to_string())
}

/// The web view is not told when its window is minimised.
#[tauri::command]
fn window_minimised(window: WebviewWindow) -> bool {
    matches!(window.is_minimized(), Ok(true))
}

/// Brings a minimised window back, so that an error after a shortcut is seen.
#[tauri::command]
fn reveal_window(window: WebviewWindow) {
    if matches!(window.is_minimized(), Ok(true)) {
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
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
        .manage(capture::SavedPictures::default())
        .setup(|app| {
            app.manage(settings::SettingsState::new(app.handle()));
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
            capture::capture_front_window,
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
            recording::recording_capability,
            settings::get_settings,
            settings::set_folder,
            settings::pick_folder,
            settings::open_folder,
            settings::set_shortcut,
            settings::suspend_shortcuts,
            settings::resume_shortcuts,
            settings::listen_shortcuts,
            show_recording_state,
            window_minimised,
            reveal_window
        ])
        .build(tauri::generate_context!())
        .expect("error while building SnipRecord")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                // First, because saving a recording can take a while.
                if let Some(state) = app.try_state::<settings::SettingsState>() {
                    state.release();
                }
                recording::finalize_on_exit();
            }
        });
}
