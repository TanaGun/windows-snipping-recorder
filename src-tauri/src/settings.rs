//! The settings file, the save folders and the commands of the settings page.
//!
//! A new setting is a field of `Settings` and of `Stored`, a command that changes it through
//! `SettingsState::change`, and its place in `View`.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{File, OpenOptions},
    io::Write,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
};

use serde::{Deserialize, Serialize};
use tauri::{ipc::Channel, AppHandle, Manager, State};
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        },
        UI::{
            Shell::{
                FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
                ShellExecuteW, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
};

use crate::{
    captures_dir, default_recordings_dir,
    shortcuts::{Hotkeys, Shortcut},
    timestamp,
};

const FILE_NAME: &str = "settings.json";

/// What a shortcut can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Region,
    Window,
    FullScreen,
    Scrolling,
    Recording,
}

impl Action {
    const ALL: [Self; 5] = [
        Self::Region,
        Self::Window,
        Self::FullScreen,
        Self::Scrolling,
        Self::Recording,
    ];

    /// The name in the settings file.
    fn name(self) -> &'static str {
        match self {
            Self::Region => "region",
            Self::Window => "window",
            Self::FullScreen => "fullScreen",
            Self::Scrolling => "scrolling",
            Self::Recording => "recording",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Region => "Region",
            Self::Window => "Active window",
            Self::FullScreen => "Full screen",
            Self::Scrolling => "Scrolling",
            Self::Recording => "Start / stop recording",
        }
    }

    fn default_shortcut(self) -> Shortcut {
        let digit = self as usize + 1;
        Shortcut::parse(&format!("Ctrl+Alt+Digit{digit}")).expect("the defaults are valid")
    }

    /// The id of the registration.
    fn id(self) -> i32 {
        self as i32 + 1
    }

    fn from_id(id: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.id() == id)
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Folder {
    Pictures,
    Recordings,
}

impl Folder {
    fn label(self) -> &'static str {
        match self {
            Self::Pictures => "pictures",
            Self::Recordings => "recordings",
        }
    }

    fn default_dir(self, app: &AppHandle) -> Result<PathBuf, String> {
        match self {
            Self::Pictures => captures_dir(app),
            Self::Recordings => default_recordings_dir(app),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// `None` is the default folder.
    picture_folder: Option<PathBuf>,
    recording_folder: Option<PathBuf>,
    /// Every action; `None` is off.
    shortcuts: BTreeMap<Action, Option<Shortcut>>,
}

/// The file. Anything may be missing, and what is unknown is ignored.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Stored {
    picture_folder: Option<PathBuf>,
    recording_folder: Option<PathBuf>,
    shortcuts: BTreeMap<String, Option<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            picture_folder: None,
            recording_folder: None,
            shortcuts: Action::ALL
                .map(|action| (action, Some(action.default_shortcut())))
                .into(),
        }
    }
}

impl Settings {
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        // Some editors put a byte order mark in front.
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        // serde would also read a list into the fields.
        if !value.is_object() {
            return Err("it does not hold settings".into());
        }
        let stored: Stored = serde_json::from_value(value).map_err(|error| error.to_string())?;
        for folder in [&stored.picture_folder, &stored.recording_folder]
            .into_iter()
            .flatten()
        {
            if !folder.is_absolute() {
                return Err(format!("{} is not a full folder path", folder.display()));
            }
        }
        let mut shortcuts = BTreeMap::new();
        for action in Action::ALL {
            let Some(value) = stored.shortcuts.get(action.name()) else {
                continue;
            };
            let shortcut = value.as_deref().map(Shortcut::parse).transpose()?;
            if shortcut.is_some() && shortcuts.values().any(|other| *other == shortcut) {
                return Err("two actions have the same shortcut".into());
            }
            shortcuts.insert(action, shortcut);
        }
        // A default that the user has given to something else stays off.
        for action in Action::ALL {
            if !shortcuts.contains_key(&action) {
                let default = Some(action.default_shortcut());
                let taken = shortcuts.values().any(|other| *other == default);
                shortcuts.insert(action, default.filter(|_| !taken));
            }
        }
        Ok(Self {
            picture_folder: stored.picture_folder,
            recording_folder: stored.recording_folder,
            shortcuts,
        })
    }

    fn to_json(&self) -> Result<Vec<u8>, String> {
        let stored = Stored {
            picture_folder: self.picture_folder.clone(),
            recording_folder: self.recording_folder.clone(),
            shortcuts: self
                .shortcuts
                .iter()
                .map(|(action, shortcut)| {
                    let value = shortcut.as_ref().map(Shortcut::to_string);
                    (action.name().to_string(), value)
                })
                .collect(),
        };
        serde_json::to_vec_pretty(&stored).map_err(|error| error.to_string())
    }

    fn folder(&self, folder: Folder) -> Option<&PathBuf> {
        match folder {
            Folder::Pictures => self.picture_folder.as_ref(),
            Folder::Recordings => self.recording_folder.as_ref(),
        }
    }

    fn used_by(&self, shortcut: &Shortcut, except: Action) -> Option<Action> {
        self.shortcuts
            .iter()
            .find(|(action, other)| **action != except && other.as_ref() == Some(shortcut))
            .map(|(action, _)| *action)
    }
}

struct Loaded {
    settings: Settings,
    notice: Option<String>,
    /// False if saving would destroy a file that could not be read or moved aside.
    writable: bool,
}

fn load(file: &Path) -> Loaded {
    let fallback = |notice, writable| Loaded {
        settings: Settings::default(),
        notice,
        writable,
    };
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return fallback(None, true),
        Err(error) => {
            let notice = format!(
                "The settings could not be read, so the defaults are used and changes are not \
                 saved: {error}"
            );
            return fallback(Some(notice), false);
        }
    };
    match Settings::parse(&bytes) {
        Ok(settings) => Loaded {
            settings,
            notice: None,
            writable: true,
        },
        Err(error) => {
            let kept = file.with_file_name(format!("settings.damaged-{}.json", timestamp()));
            let moved = std::fs::rename(file, &kept).is_ok();
            let notice = if moved {
                format!(
                    "The settings file was damaged ({error}), so the defaults are used. The \
                     damaged file was kept as {}",
                    kept.display()
                )
            } else {
                format!(
                    "The settings file is damaged ({error}), so the defaults are used and \
                     changes are not saved. Repair or remove {}",
                    file.display()
                )
            };
            fallback(Some(notice), moved)
        }
    }
}

/// Writes beside the file and then renames, so that a crash cannot leave half a file.
fn save(file: &Path, settings: &Settings) -> Result<(), String> {
    let text = settings.to_json()?;
    let temporary = file.with_extension("json.tmp");
    let written = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| {
            let mut output = File::create(&temporary)?;
            output.write_all(&text)?;
            output.sync_all()
        })
        .and_then(|()| std::fs::rename(&temporary, file));
    written.map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        format!("The settings could not be saved: {error}")
    })
}

/// Whether a file can really be created and removed in `folder`.
fn check_folder(folder: &Path) -> Result<(), String> {
    let name = folder.display();
    if !folder.is_absolute() {
        return Err(format!("{name} is not a full folder path."));
    }
    match std::fs::metadata(folder) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(format!("{name} is not a folder.")),
        Err(error) => return Err(format!("{name} cannot be opened: {error}")),
    }
    let probe = folder.join(format!(
        ".sniprecord-test-{}-{}",
        std::process::id(),
        timestamp()
    ));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .and_then(|mut file| file.write_all(b"test"))
        .map_err(|error| {
            let _ = std::fs::remove_file(&probe);
            format!("SnipRecord cannot create files in {name}: {error}")
        })?;
    std::fs::remove_file(&probe)
        .map_err(|error| format!("SnipRecord cannot remove files in {name}: {error}"))
}

#[derive(Clone, Serialize)]
pub struct ShortcutPressed {
    action: Action,
    /// The window that was in front.
    handle: isize,
}

type Listener = Arc<Mutex<Option<Channel<ShortcutPressed>>>>;

struct Inner {
    settings: Settings,
    file: PathBuf,
    writable: bool,
    /// What went wrong while loading.
    notice: Option<String>,
    /// Shortcuts that Windows refused at the last registration.
    refused: Vec<Action>,
}

pub struct SettingsState {
    inner: Mutex<Inner>,
    hotkeys: Result<Hotkeys, String>,
    listener: Listener,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SettingsState {
    /// Reads the settings and registers the shortcuts.
    pub fn new(app: &AppHandle) -> Self {
        let file = app.path().app_config_dir().map(|dir| dir.join(FILE_NAME));
        let loaded = match &file {
            Ok(file) => load(file),
            Err(error) => Loaded {
                settings: Settings::default(),
                notice: Some(format!(
                    "The settings folder is unavailable, so the defaults are used: {error}"
                )),
                writable: false,
            },
        };
        let listener = Listener::default();
        let pressed = listener.clone();
        let hotkeys = Hotkeys::start(move |id, handle| {
            if let (Some(action), Some(channel)) = (Action::from_id(id), lock(&pressed).as_ref()) {
                let _ = channel.send(ShortcutPressed { action, handle });
            }
        });
        let state = Self {
            inner: Mutex::new(Inner {
                settings: loaded.settings,
                file: file.unwrap_or_default(),
                writable: loaded.writable,
                notice: loaded.notice,
                refused: Vec::new(),
            }),
            hotkeys,
            listener,
        };
        state.register(&mut lock(&state.inner));
        state
    }

    fn register(&self, inner: &mut Inner) {
        let wanted: Vec<(i32, Shortcut)> = inner
            .settings
            .shortcuts
            .iter()
            .filter_map(|(action, shortcut)| Some((action.id(), shortcut.clone()?)))
            .collect();
        let refused = match &self.hotkeys {
            Ok(hotkeys) => hotkeys.register(wanted),
            Err(_) => wanted.into_iter().map(|(id, _)| id).collect(),
        };
        inner.refused = refused.into_iter().filter_map(Action::from_id).collect();
    }

    /// Lets go of every shortcut until `resume`.
    pub fn release(&self) {
        if let Ok(hotkeys) = &self.hotkeys {
            hotkeys.register(Vec::new());
        }
    }

    /// Saves a changed copy of the settings; nothing changes if that fails.
    fn change(inner: &mut Inner, edit: impl FnOnce(&mut Settings)) -> Result<(), String> {
        if !inner.writable {
            return Err(
                "Changes cannot be saved, because the settings file could not be read.".into(),
            );
        }
        let mut next = inner.settings.clone();
        edit(&mut next);
        save(&inner.file, &next)?;
        inner.settings = next;
        Ok(())
    }

    fn chosen(&self, folder: Folder) -> Option<PathBuf> {
        lock(&self.inner).settings.folder(folder).cloned()
    }
}

/// The folder chosen for `folder`, whether or not it is usable now.
pub fn chosen_folder(app: &AppHandle, folder: Folder) -> Option<PathBuf> {
    app.state::<SettingsState>().chosen(folder)
}

/// Where to save now. A chosen folder that is not usable is an error, not replaced.
pub fn usable_folder(app: &AppHandle, folder: Folder) -> Result<PathBuf, String> {
    let Some(chosen) = chosen_folder(app, folder) else {
        return folder.default_dir(app);
    };
    check_folder(&chosen).map_err(|error| {
        format!(
            "The {} folder is not available. {error}\nReconnect it or choose another one in \
             Settings.",
            folder.label()
        )
    })?;
    Ok(chosen)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    path: String,
    is_default: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutView {
    action: Action,
    name: &'static str,
    /// The stored form, and the one shown; `None` is off.
    value: Option<String>,
    label: Option<String>,
    default_value: String,
    /// Windows did not give it to SnipRecord.
    refused: bool,
}

#[derive(Serialize)]
pub struct View {
    pictures: FolderView,
    recordings: FolderView,
    shortcuts: Vec<ShortcutView>,
    notice: Option<String>,
}

fn view(app: &AppHandle, inner: &Inner) -> View {
    let folder = |folder: Folder| {
        let chosen = inner.settings.folder(folder);
        let path = chosen
            .cloned()
            .map_or_else(|| folder.default_dir(app), Ok)
            .map_or_else(|error| error, |path| path.to_string_lossy().into_owned());
        FolderView {
            path,
            is_default: chosen.is_none(),
        }
    };
    View {
        pictures: folder(Folder::Pictures),
        recordings: folder(Folder::Recordings),
        shortcuts: Action::ALL
            .into_iter()
            .map(|action| {
                let shortcut = inner.settings.shortcuts.get(&action).cloned().flatten();
                ShortcutView {
                    action,
                    name: action.label(),
                    value: shortcut.as_ref().map(Shortcut::to_string),
                    label: shortcut.as_ref().map(Shortcut::label),
                    default_value: action.default_shortcut().to_string(),
                    refused: inner.refused.contains(&action),
                }
            })
            .collect(),
        notice: inner.notice.clone(),
    }
}

#[tauri::command]
pub fn get_settings(app: AppHandle, state: State<'_, SettingsState>) -> View {
    view(&app, &lock(&state.inner))
}

/// `None` goes back to the default folder. The old folder is kept if the new one fails.
#[tauri::command(async)]
pub fn set_folder(
    app: AppHandle,
    state: State<'_, SettingsState>,
    folder: Folder,
    path: Option<String>,
) -> Result<View, String> {
    let path = path.map(PathBuf::from);
    if let Some(path) = &path {
        check_folder(path)?;
    }
    let mut inner = lock(&state.inner);
    SettingsState::change(&mut inner, |settings| match folder {
        Folder::Pictures => settings.picture_folder = path,
        Folder::Recordings => settings.recording_folder = path,
    })?;
    Ok(view(&app, &inner))
}

fn current_folder(app: &AppHandle, folder: Folder) -> Result<PathBuf, String> {
    chosen_folder(app, folder).map_or_else(|| folder.default_dir(app), Ok)
}

/// Runs `work` on a thread of its own with COM set up, as the shell requires.
fn on_shell_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    thread::spawn(move || {
        // SAFETY: a new thread, and `work` drops its COM objects before this returns.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                .ok()
                .map_err(|error| error.to_string())?;
            let result = work();
            CoUninitialize();
            result
        }
    })
    .join()
    .map_err(|_| "The Windows dialog failed.".to_string())?
}

/// The Windows folder dialog. `None` means cancelled.
fn folder_dialog(owner: isize, start: &Path) -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: called with COM set up, and the returned name is freed here.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        let start: windows::core::Result<IShellItem> =
            SHCreateItemFromParsingName(&HSTRING::from(start), None);
        if let Ok(start) = start {
            let _ = dialog.SetFolder(&start);
        }
        if let Err(error) = dialog.Show(Some(HWND(owner as *mut _))) {
            if error.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(None);
            }
            return Err(error);
        }
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0 as *const _));
        Ok(Some(path))
    }
}

/// Only asks; `set_folder` checks and stores the answer.
#[tauri::command(async)]
pub fn pick_folder(app: AppHandle, folder: Folder) -> Result<Option<String>, String> {
    let owner = app
        .get_webview_window("main")
        .and_then(|window| window.hwnd().ok())
        .map_or(0, |hwnd| hwnd.0 as isize);
    let start = current_folder(&app, folder)?;
    let picked =
        on_shell_thread(move || folder_dialog(owner, &start).map_err(|error| error.to_string()))?;
    Ok(picked.map(|path| path.to_string_lossy().into_owned()))
}

#[tauri::command(async)]
pub fn open_folder(app: AppHandle, folder: Folder) -> Result<(), String> {
    let path = current_folder(&app, folder)?;
    if !path.is_dir() {
        return Err(format!("{} cannot be opened.", path.display()));
    }
    // The trailing separator keeps the shell from starting a program of the same name.
    let target = HSTRING::from(path.join("").as_os_str());
    on_shell_thread(move || {
        // SAFETY: every pointer is valid for the call.
        let result = unsafe { ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL) };
        if result.0 as usize > 32 {
            Ok(())
        } else {
            Err("Windows could not open the folder.".into())
        }
    })
}

// The shortcut commands run on the main thread, so they take effect in the order sent.

/// Sets or, with `None`, turns off a shortcut. The old one is kept if this fails.
#[tauri::command]
pub fn set_shortcut(
    app: AppHandle,
    state: State<'_, SettingsState>,
    action: Action,
    shortcut: Option<String>,
) -> Result<View, String> {
    let mut inner = lock(&state.inner);
    let outcome = change_shortcut(&state, &mut inner, action, shortcut);
    state.register(&mut inner);
    outcome.map(|()| view(&app, &inner))
}

fn change_shortcut(
    state: &SettingsState,
    inner: &mut Inner,
    action: Action,
    shortcut: Option<String>,
) -> Result<(), String> {
    let shortcut = shortcut.as_deref().map(Shortcut::parse).transpose()?;
    if let Some(shortcut) = &shortcut {
        if let Some(other) = inner.settings.used_by(shortcut, action) {
            return Err(format!(
                "{} is already used by {}.",
                shortcut.label(),
                other.label()
            ));
        }
        // Try it alone; the caller registers the whole set again.
        let hotkeys = state.hotkeys.as_ref().map_err(Clone::clone)?;
        if !hotkeys
            .register(vec![(action.id(), shortcut.clone())])
            .is_empty()
        {
            return Err(format!(
                "Windows refused {}: another program or Windows itself is using it.",
                shortcut.label()
            ));
        }
    }
    SettingsState::change(inner, |settings| {
        settings.shortcuts.insert(action, shortcut);
    })
}

#[tauri::command]
pub fn suspend_shortcuts(state: State<'_, SettingsState>) {
    state.release();
}

#[tauri::command]
pub fn resume_shortcuts(app: AppHandle, state: State<'_, SettingsState>) -> View {
    let mut inner = lock(&state.inner);
    state.register(&mut inner);
    view(&app, &inner)
}

/// Where pressed shortcuts are reported.
#[tauri::command]
pub fn listen_shortcuts(state: State<'_, SettingsState>, channel: Channel<ShortcutPressed>) {
    *lock(&state.listener) = Some(channel);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own under `target`, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("test-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn text(settings: &Settings, action: Action) -> Option<String> {
        settings.shortcuts[&action]
            .as_ref()
            .map(Shortcut::to_string)
    }

    #[test]
    fn the_defaults_are_ctrl_alt_and_a_digit() {
        let settings = Settings::default();
        for (number, action) in Action::ALL.into_iter().enumerate() {
            let expected = format!("Ctrl+Alt+Digit{}", number + 1);
            assert_eq!(text(&settings, action), Some(expected));
        }
    }

    #[test]
    fn missing_and_unknown_fields_are_fine() {
        assert_eq!(Settings::parse(b"{}").unwrap(), Settings::default());
        assert_eq!(
            Settings::parse(b"\xef\xbb\xbf{}").unwrap(),
            Settings::default()
        );
        let settings = Settings::parse(
            br#"{"future":[1],"shortcuts":{"region":null,"window":"F9","other":"nonsense"}}"#,
        )
        .unwrap();
        assert_eq!(text(&settings, Action::Region), None);
        assert_eq!(text(&settings, Action::Window), Some("F9".into()));
        assert_eq!(
            text(&settings, Action::FullScreen),
            Some("Ctrl+Alt+Digit3".into())
        );
    }

    #[test]
    fn a_default_that_is_already_taken_stays_off() {
        let settings = Settings::parse(br#"{"shortcuts":{"recording":"Ctrl+Alt+Digit1"}}"#);
        let settings = settings.unwrap();
        assert_eq!(text(&settings, Action::Region), None);
        assert_eq!(
            text(&settings, Action::Recording),
            Some("Ctrl+Alt+Digit1".into())
        );
    }

    #[test]
    fn damaged_content_is_refused() {
        for bytes in [
            &b""[..],
            b"{\"shortcuts\":",
            b"[]",
            b"null",
            br#"{"pictureFolder":5}"#,
            br#"{"pictureFolder":"relative"}"#,
            br#"{"shortcuts":{"region":"KeyA"}}"#,
            br#"{"shortcuts":{"region":"F9","window":"F9"}}"#,
        ] {
            let shown = String::from_utf8_lossy(bytes);
            assert!(Settings::parse(bytes).is_err(), "{shown}");
        }
    }

    #[test]
    fn saved_settings_are_read_back_and_leave_no_temporary_file() {
        let scratch = Scratch::new("settings");
        let file = scratch.0.join("new folder").join(FILE_NAME);
        let mut settings = Settings {
            picture_folder: Some(scratch.0.join("รูป ภาพ")),
            ..Settings::default()
        };
        settings.shortcuts.insert(Action::Scrolling, None);
        save(&file, &settings).unwrap();
        // A second time, over the existing file.
        save(&file, &settings).unwrap();
        let loaded = load(&file);
        assert_eq!(loaded.settings, settings);
        assert!(loaded.notice.is_none() && loaded.writable);
        assert_eq!(
            std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
            1
        );
    }

    #[test]
    fn a_damaged_file_gives_the_defaults_and_is_kept() {
        let scratch = Scratch::new("damaged");
        let file = scratch.0.join(FILE_NAME);
        let missing = load(&file);
        assert!(missing.notice.is_none() && missing.writable);
        std::fs::write(&file, b"{ half").unwrap();
        let loaded = load(&file);
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.writable);
        assert!(loaded.notice.unwrap().contains("settings.damaged-"));
        assert!(!file.exists());
        let kept = std::fs::read_dir(&scratch.0)
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(kept.path()).unwrap(), b"{ half");
    }

    #[test]
    fn a_folder_is_accepted_only_if_files_can_be_made_in_it() {
        let scratch = Scratch::new("folders");
        let good = scratch.0.join("มี ช่องว่าง");
        std::fs::create_dir_all(&good).unwrap();
        check_folder(&good).unwrap();
        assert_eq!(std::fs::read_dir(&good).unwrap().count(), 0);
        assert!(check_folder(&scratch.0.join("missing")).is_err());
        let file = scratch.0.join("file");
        std::fs::write(&file, b"x").unwrap();
        assert!(check_folder(&file).unwrap_err().contains("not a folder"));
        assert!(check_folder(Path::new("relative")).is_err());
    }
}
