//! Saving and copying what the preview page has drawn.
//!
//! The page sends the finished picture as PNG data, never a path. `save_edited` writes it
//! into the pictures folder under a name made here; `save_picture_as` writes it where the
//! user says in the Windows dialog.

use std::{
    fs::File,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

use image::{ImageFormat, ImageReader, RgbaImage};
use serde::Serialize;
use tauri::{
    ipc::{InvokeBody, Request},
    AppHandle, Manager, WebviewWindow,
};
use windows::{
    core::{w, BOOL, HSTRING, PCWSTR},
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND, LPARAM},
        System::{
            Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
            Threading::GetCurrentThreadId,
        },
        UI::{
            Shell::{
                Common::COMDLG_FILTERSPEC, FileSaveDialog, IFileSaveDialog, IShellItem,
                SHCreateItemFromParsingName, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
                FOS_STRICTFILETYPES, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                EnumThreadWindows, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
            },
        },
    },
};

use crate::{
    capture::{self, SavedPictures},
    captures_dir,
    names::{Kind, Time},
    preview::{self, Outcome},
    settings::{chosen_folder, on_shell_thread, Folder, SettingsState},
    timestamp,
};

/// The Save as dialog is open. No capture starts meanwhile.
static DIALOG: AtomicBool = AtomicBool::new(false);

pub fn dialog_open() -> bool {
    DIALOG.load(Ordering::SeqCst)
}

#[derive(Serialize)]
pub struct Saved {
    path: String,
    /// Where it went, and what the user should know about that.
    message: String,
}

/// What came with a request of the preview page.
struct Sent<'a> {
    id: u64,
    /// The PNG data; empty for the picture as it was captured.
    png: &'a [u8],
    width: u32,
    height: u32,
    /// Something was hidden in it.
    hidden: bool,
    /// The app asked for this, before a new capture or Quit.
    flush: bool,
}

fn sent<'a>(window: &WebviewWindow, request: &'a Request<'_>) -> Result<Sent<'a>, String> {
    if window.label() != preview::LABEL {
        return Err("Only the preview can do this.".into());
    }
    let number = |name: &str| {
        request
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let InvokeBody::Raw(png) = request.body() else {
        return Err("No picture was received.".into());
    };
    Ok(Sent {
        id: number("x-id"),
        png,
        width: u32::try_from(number("x-width")).unwrap_or(0),
        height: u32::try_from(number("x-height")).unwrap_or(0),
        hidden: number("x-hidden") == 1,
        flush: number("x-flush") == 1,
    })
}

/// The picture in `png`, if it is a whole one of the size expected and no larger than the
/// original. A capture is opaque, so anything else did not come out as drawn.
fn checked_png(png: &[u8], size: (u32, u32), original: (u32, u32)) -> Result<RgbaImage, String> {
    let (width, height) = size;
    if width == 0 || height == 0 || width > original.0 || height > original.1 {
        return Err("The edited picture does not have a possible size.".into());
    }
    let invalid = |error| format!("The edited picture is not a valid PNG: {error}");
    // From the header first, so that nothing is unpacked for a size that was not said.
    let header = ImageReader::with_format(Cursor::new(png), ImageFormat::Png)
        .into_dimensions()
        .map_err(invalid)?;
    if header != size {
        return Err("The edited picture does not have the expected size.".into());
    }
    let image = image::load_from_memory_with_format(png, ImageFormat::Png)
        .map_err(invalid)?
        .into_rgba8();
    if image
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .any(|p| p[3] != 255)
    {
        return Err("The edited picture came out incomplete.".into());
    }
    Ok(image)
}

/// Says where a picture went. `original` is named if something was hidden and it is a
/// different file, because it still has all of it.
fn saved_message(path: &str, notice: Option<&str>, original: Option<&str>) -> String {
    let mut message = format!("Saved as {path}");
    if let Some(notice) = notice {
        message = format!("{message}\n{notice}");
    }
    if let Some(original) = original {
        message = format!(
            "{message}\nThe original file still has what you hid: {original}\nDelete it \
             yourself if it must not be kept."
        );
    }
    message
}

fn hidden_warning(original: &str) -> String {
    format!("Edits saved. The original still has what you hid:\n{original}")
}

fn edited_name(stem: &str) -> String {
    format!("{stem} (edited).png")
}

fn write_edited(app: &AppHandle, sent: &Sent<'_>) -> Result<Saved, String> {
    let original = preview::shot_path(sent.id)?;
    checked_png(
        sent.png,
        (sent.width, sent.height),
        preview::shot_size(sent.id)?,
    )?;
    let stem = app.state::<SettingsState>().options().name_format.stem(
        Kind::Picture,
        Time::now(),
        &timestamp(),
    );
    let (path, notice) = capture::write_png(
        sent.png,
        chosen_folder(app, Folder::Pictures).as_deref(),
        || captures_dir(app),
        &edited_name(&stem),
    )?;
    app.state::<SavedPictures>().add(&path);
    let path = path.to_string_lossy().into_owned();
    let message = saved_message(
        &path,
        notice.as_deref(),
        sent.hidden.then_some(original.as_str()),
    );
    Ok(Saved { path, message })
}

/// A new file in the pictures folder. The original is not touched.
#[tauri::command(async)]
pub fn save_edited(
    window: WebviewWindow,
    app: AppHandle,
    request: Request<'_>,
) -> Result<Saved, String> {
    let sent = sent(&window, &request)?;
    let saved = write_edited(&app, &sent);
    if sent.flush {
        let outcome = Outcome {
            result: saved
                .as_ref()
                .map(|saved| saved.message.clone())
                .map_err(Clone::clone),
            warning: preview::shot_path(sent.id)
                .ok()
                .filter(|_| sent.hidden && saved.is_ok())
                .map(|original| hidden_warning(&original)),
        };
        preview::flushed(&app, sent.id, outcome);
    }
    saved
}

/// Writes beside the target and then renames, so that a failure leaves what was there.
fn replace_file(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let temporary = target.with_file_name(format!(
        ".sniprecord-save-{}-{}.tmp",
        std::process::id(),
        timestamp()
    ));
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| error.to_string())?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    written
        .and_then(|()| std::fs::rename(&temporary, target))
        .map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            error.to_string()
        })
}

/// The path with the extension of a PNG. The dialog asked about replacing `chosen` only, so
/// a name made here must be a new one.
fn png_path(chosen: PathBuf) -> Result<PathBuf, String> {
    if chosen
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
    {
        return Ok(chosen);
    }
    let mut name = chosen.into_os_string();
    name.push(".png");
    let path = PathBuf::from(name);
    if path.exists() {
        return Err(format!(
            "{} is already there. Choose it in the dialog to replace it.",
            path.display()
        ));
    }
    Ok(path)
}

unsafe extern "system" fn exclude(window: HWND, _: LPARAM) -> BOOL {
    let _ = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
    BOOL(1)
}

/// The Windows save dialog. `None` means cancelled. It asks before a file is replaced.
fn save_dialog(owner: isize, folder: &Path, name: &str) -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: called with COM set up, every pointer outlives its call, and the returned
    // name is freed here.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()? | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM | FOS_STRICTFILETYPES,
        )?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("PNG picture"),
            pszSpec: w!("*.png"),
        }])?;
        dialog.SetDefaultExtension(w!("png"))?;
        let name = HSTRING::from(name);
        dialog.SetFileName(PCWSTR(name.as_ptr()))?;
        let folder: windows::core::Result<IShellItem> =
            SHCreateItemFromParsingName(&HSTRING::from(folder), None);
        if let Ok(folder) = folder {
            let _ = dialog.SetFolder(&folder);
        }

        // Keeps the dialog and its questions out of recordings. It runs its own loop on
        // this thread, so another one marks its windows as they appear.
        let open = Arc::new(AtomicBool::new(true));
        let thread_id = GetCurrentThreadId();
        let watching = open.clone();
        let watcher = thread::spawn(move || {
            while watching.load(Ordering::SeqCst) {
                let _ = EnumThreadWindows(thread_id, Some(exclude), LPARAM(0));
                thread::sleep(Duration::from_millis(15));
            }
        });
        let shown = dialog.Show(Some(HWND(owner as *mut _)));
        open.store(false, Ordering::SeqCst);
        let _ = watcher.join();
        if let Err(error) = shown {
            if error.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(None);
            }
            return Err(error);
        }
        let chosen = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = chosen.to_string();
        CoTaskMemFree(Some(chosen.0 as *const _));
        Ok(Some(PathBuf::from(path?)))
    }
}

/// Lets captures start again however the dialog ends.
struct DialogGuard;

impl DialogGuard {
    fn open() -> Result<Self, String> {
        if DIALOG.swap(true, Ordering::SeqCst) {
            return Err("The Save as window is already open.".into());
        }
        let guard = Self;
        if capture::active() {
            return Err("A picture is being taken. Try again afterwards.".into());
        }
        Ok(guard)
    }
}

impl Drop for DialogGuard {
    fn drop(&mut self) {
        DIALOG.store(false, Ordering::SeqCst);
    }
}

/// Where the user says, edited or as captured. `None` if cancelled.
#[tauri::command(async)]
pub fn save_picture_as(
    window: WebviewWindow,
    app: AppHandle,
    request: Request<'_>,
) -> Result<Option<Saved>, String> {
    let sent = sent(&window, &request)?;
    let original = PathBuf::from(preview::shot_path(sent.id)?);
    let edited = !sent.png.is_empty();
    if edited {
        checked_png(
            sent.png,
            (sent.width, sent.height),
            preview::shot_size(sent.id)?,
        )?;
    }
    let stem = original
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = if edited {
        edited_name(&stem)
    } else {
        format!("{stem}.png")
    };
    let folder = match chosen_folder(&app, Folder::Pictures) {
        Some(folder) => folder,
        None => captures_dir(&app)?,
    };
    let owner = window.hwnd().map_err(|error| error.to_string())?.0 as isize;
    let chosen = {
        let _dialog = DialogGuard::open()?;
        on_shell_thread(move || {
            save_dialog(owner, &folder, &name).map_err(|error| error.to_string())
        })?
    };
    let Some(chosen) = chosen else {
        return Ok(None);
    };
    let target = png_path(chosen)?;
    let bytes = if edited {
        sent.png.to_vec()
    } else {
        std::fs::read(&original)
            .map_err(|error| format!("The picture could not be read: {error}"))?
    };
    replace_file(&target, &bytes)
        .map_err(|error| format!("Could not save {}: {error}", target.display()))?;
    app.state::<SavedPictures>().add(&target);
    let replaced_original = target.canonicalize().ok() == original.canonicalize().ok();
    let path = target.to_string_lossy().into_owned();
    let original = original.to_string_lossy();
    let message = saved_message(
        &path,
        None,
        (sent.hidden && !replaced_original).then_some(&*original),
    );
    Ok(Some(Saved { path, message }))
}

/// The edited picture on the clipboard, as the Copy button does with a saved one.
#[tauri::command(async)]
pub fn copy_edited(window: WebviewWindow, request: Request<'_>) -> Result<(), String> {
    let sent = sent(&window, &request)?;
    let image = checked_png(
        sent.png,
        (sent.width, sent.height),
        preview::shot_size(sent.id)?,
    )?;
    let (width, height) = image.dimensions();
    capture::set_clipboard(width, height, image.into_raw().into(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(image: &RgbaImage) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    fn scratch(name: &str) -> PathBuf {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-editing-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn only_a_whole_png_of_the_expected_size_is_accepted() {
        let opaque = RgbaImage::from_pixel(4, 3, image::Rgba([1, 2, 3, 255]));
        let bytes = png(&opaque);
        assert_eq!(checked_png(&bytes, (4, 3), (4, 3)).unwrap(), opaque);
        assert!(checked_png(&bytes, (4, 3), (8, 8)).is_ok());
        // Another size than said, larger than the original, or none.
        assert!(checked_png(&bytes, (3, 3), (8, 8)).is_err());
        assert!(checked_png(&bytes, (4, 3), (4, 2)).is_err());
        assert!(checked_png(&bytes, (0, 0), (8, 8)).is_err());
        // Cut off, not a PNG, or empty.
        assert!(checked_png(&bytes[..bytes.len() / 2], (4, 3), (8, 8)).is_err());
        assert!(checked_png(b"MZ not a picture", (4, 3), (8, 8)).is_err());
        assert!(checked_png(b"", (4, 3), (8, 8)).is_err());
        // What a canvas that could not be made gives.
        let empty = png(&RgbaImage::new(4, 3));
        assert!(checked_png(&empty, (4, 3), (8, 8)).is_err());
    }

    #[test]
    fn a_hidden_area_is_said_with_where_the_original_is() {
        assert_eq!(saved_message("b.png", None, None), "Saved as b.png");
        let message = saved_message("b.png", Some("In the default folder."), Some("a.png"));
        assert!(message.starts_with("Saved as b.png\nIn the default folder.\n"));
        assert!(message.contains("still has what you hid: a.png"));
        assert_eq!(edited_name("shot"), "shot (edited).png");
    }

    #[test]
    fn a_file_is_replaced_as_a_whole_or_not_at_all() {
        let folder = scratch("replace");
        let target = folder.join("a.png");
        replace_file(&target, b"first").unwrap();
        replace_file(&target, b"second").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"second");
        // A file that may not be changed stays as it is.
        let mut permissions = std::fs::metadata(&target).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&target, permissions.clone()).unwrap();
        assert!(replace_file(&target, b"third").is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"second");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(&target, permissions).unwrap();
        assert!(replace_file(&folder.join("missing").join("a.png"), b"x").is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn another_extension_gets_png_added_but_replaces_nothing() {
        let folder = scratch("extension");
        assert_eq!(
            png_path(folder.join("a.PNG")).unwrap(),
            folder.join("a.PNG")
        );
        assert_eq!(
            png_path(folder.join("a.jpg")).unwrap(),
            folder.join("a.jpg.png")
        );
        std::fs::write(folder.join("b.png"), b"x").unwrap();
        assert!(png_path(folder.join("b")).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
