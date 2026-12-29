mod appearance;
pub mod audio;
mod capture;
mod editing;
mod fonts;
mod history;
mod menu;
mod names;
mod preview;
mod recording;
mod recycle;
mod region;
mod scroll;
mod settings;
mod shell;
mod shortcuts;
mod startup;

use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use tauri::{AppHandle, Manager, RunEvent, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

const MAIN: &str = "main";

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
fn show_recording_state(
    window: WebviewWindow,
    recording: bool,
    paused: bool,
) -> Result<(), String> {
    let title = match (recording, paused) {
        (true, true) => "Paused - SnipRecord",
        (true, false) => "● Recording - SnipRecord",
        _ => "SnipRecord",
    };
    window.set_title(title).map_err(|error| error.to_string())
}

/// Minimised or in the tray. The web view is not told either.
#[tauri::command]
fn window_minimised(window: WebviewWindow) -> bool {
    matches!(window.is_minimized(), Ok(true)) || matches!(window.is_visible(), Ok(false))
}

/// Says it with a Windows notification, unless the window is in front, where it shows.
/// `brief` takes it away again after a moment; `hidden_only` says nothing while the window
/// is anywhere on the screen.
#[tauri::command]
fn announce(window: WebviewWindow, message: String, failure: bool, brief: bool, hidden_only: bool) {
    let in_front = window.hwnd().is_ok_and(|hwnd| {
        // SAFETY: only returns a handle.
        hwnd.0 == unsafe { GetForegroundWindow() }.0
    });
    if window_minimised(window.clone()) || (!hidden_only && !in_front) {
        shell::notify(&message, failure, brief);
    }
}

fn open_main(app: &AppHandle) {
    // During a capture the window must stay away; it comes back by itself.
    if capture::active() {
        return;
    }
    if let Some(window) = app.get_webview_window(MAIN) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// What the tray icon, a second start and Windows ask for.
fn handle_request(app: &AppHandle, request: shell::Request) {
    let open = || {
        let app = app.clone();
        let _ = app.clone().run_on_main_thread(move || open_main(&app));
    };
    let settings = app.state::<settings::SettingsState>();
    match request {
        shell::Request::Open => open(),
        shell::Request::History => {
            open();
            settings.request("history", 0);
        }
        shell::Request::Settings => {
            open();
            settings.request("settings", 0);
        }
        // A window of SnipRecord in front stands for the window behind it.
        shell::Request::Act(action) => settings.request(action.name(), shell::handle()),
        shell::Request::Quit => preview::quit(app),
        // On this thread, so that Windows waits.
        shell::Request::EndSession => recording::finalize_on_exit(),
    }
}

/// Closing the main window leaves SnipRecord in the tray, or quits.
fn close_main(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN) else {
        return;
    };
    let _ = window.hide();
    let settings = app.state::<settings::SettingsState>();
    // Without the icon there would be no way back.
    if !settings.options().keep_in_tray || !shell::has_icon() {
        preview::quit(app);
        return;
    }
    // The page may have been waiting for new keys.
    settings.resume();
    if settings.take_tray_hint() {
        shell::notify(
            "SnipRecord is still running in the tray. Use its icon to open or quit it.",
            false,
            false,
        );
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

/// The main window, made here and not from the configuration alone, because it must have
/// its colour mode from the start. Settings that cannot be read give Light.
fn create_main(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == MAIN)
        .ok_or("The main window is not configured.")?;
    let mode = appearance::mode(app);
    WebviewWindowBuilder::from_config(app, config)?
        .theme(Some(mode.window_theme()))
        .background_color(mode.background())
        .initialization_script(mode.script())
        .build()?;
    Ok(())
}

pub fn run() {
    let in_tray = std::env::args().any(|argument| argument == startup::TRAY_ARGUMENT);
    if !shell::claim_instance(!in_tray) {
        return;
    }
    tauri::Builder::default()
        .manage(region::RegionState::default())
        .manage(capture::SavedPictures::default())
        .manage(history::History::default())
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == MAIN {
                    api.prevent_close();
                    close_main(window.app_handle());
                }
            }
        })
        .setup(move |app| {
            app.manage(settings::SettingsState::new(app.handle()));
            create_main(app.handle())?;
            // The configured scope only covers Pictures; this also covers the app data
            // fallback. A failure only affects previews, so it does not stop startup.
            if let Err(error) = captures_dir(app.handle()).and_then(|captures| {
                app.asset_protocol_scope()
                    .allow_directory(captures, true)
                    .map_err(|error| error.to_string())
            }) {
                eprintln!("Capture previews may be unavailable: {error}");
            }
            if let Some(main) = app.get_webview_window(MAIN) {
                shell::set_window_icon(&main);
            }
            if let Err(error) = menu::create(app.handle()) {
                eprintln!("The capture menu is unavailable: {error}");
            }
            if let Err(error) = preview::create(app.handle()) {
                eprintln!("The preview window is unavailable: {error}");
            }
            let handle = app.handle().clone();
            shell::start(move |request| handle_request(&handle, request));
            // Created hidden, for a start in the tray.
            if !in_tray || !shell::has_icon() {
                open_main(app.handle());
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
            recording::recording_status,
            recording::recording_capability,
            settings::get_settings,
            settings::set_folder,
            settings::pick_folder,
            settings::open_folder,
            settings::set_shortcut,
            settings::suspend_shortcuts,
            settings::resume_shortcuts,
            settings::listen_shortcuts,
            settings::set_option,
            settings::set_name_format,
            settings::set_appearance,
            settings::set_autostart,
            menu::menu_listen,
            menu::menu_choose,
            preview::show_preview,
            preview::preview_listen,
            preview::preview_ready,
            preview::close_preview,
            preview::reveal_capture,
            preview::settle_edits,
            preview::preview_dirty,
            preview::preview_flush_failed,
            preview::preview_edit,
            editing::save_edited,
            editing::save_picture_as,
            editing::copy_edited,
            fonts::list_fonts,
            history::history_list,
            history::history_close,
            history::history_thumbnail,
            history::history_view,
            history::history_open,
            history::history_copy,
            history::history_reveal,
            history::history_play,
            history::history_delete,
            history::history_cancel_delete,
            show_recording_state,
            window_minimised,
            announce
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
                shell::remove_icon();
            }
        });
}
