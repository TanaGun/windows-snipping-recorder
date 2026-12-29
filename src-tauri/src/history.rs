//! The history page: the pictures and videos in the save folders, and what can be done with
//! them.
//!
//! The folders are the only record; nothing about the history is written to disk. The page
//! names a file by the number it was listed with, never by a path, and the file is checked
//! again when it is used.
//!
//! Windows can keep any use of a file waiting, as for another program that holds it. So
//! each command does its work on a thread that may block, and the others go on.

use std::{
    collections::{HashMap, HashSet},
    ffi::c_void,
    fs,
    io::{self, BufReader, Cursor, Read, Seek, SeekFrom},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};

use image::{DynamicImage, ImageFormat, ImageReader, RgbaImage};
use serde::Serialize;
use tauri::{
    async_runtime::spawn_blocking, ipc::Response, AppHandle, Manager, State, WebviewWindow,
};
use windows::{
    core::{GUID, HSTRING, PCWSTR},
    Win32::{
        Foundation::PROPERTYKEY,
        Graphics::Gdi::{
            GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        },
        System::{
            Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
            DataExchange::GetClipboardSequenceNumber,
        },
        UI::{
            Shell::{
                IShellItem, IShellItem2, IThumbnailCache, LocalThumbnailCache,
                SHCreateItemFromParsingName, ShellExecuteW, WTSAT_ARGB, WTS_EXTRACTDONOTCACHE,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
};

use crate::{
    capture, preview, recording, recycle,
    settings::{chosen_folder, on_shell_thread, Folder},
    MAIN,
};

/// The longer side of a thumbnail, in pixels.
const THUMBNAIL: u32 = 256;
/// The longest side of a large picture that is made, in pixels.
const LARGEST_VIEW: u32 = 8192;
/// Said of a large picture that was not finished, because another one was asked for.
const SUPERSEDED: &str = "superseded";
/// Of a file that is only in the cloud: reading it would download it.
const ONLINE_ONLY: u32 = 0x0000_1000 | 0x0004_0000 | 0x0040_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Picture,
    Video,
}

impl Kind {
    fn folder(self) -> Folder {
        match self {
            Self::Picture => Folder::Pictures,
            Self::Video => Folder::Recordings,
        }
    }
}

struct Found {
    path: PathBuf,
    name: String,
    kind: Kind,
    /// Milliseconds since 1970.
    modified: u64,
    size: u64,
}

#[derive(Serialize)]
pub struct Entry {
    id: u64,
    name: String,
    kind: Kind,
    modified: u64,
    size: u64,
}

#[derive(Serialize)]
pub struct Listing {
    entries: Vec<Entry>,
    /// Folders that could not be read.
    notices: Vec<String>,
}

#[derive(Default)]
struct Listed {
    files: HashMap<u64, (PathBuf, Kind)>,
    last_id: u64,
    /// The deletions that Windows has not answered yet, by the number of the file.
    deleting: HashMap<u64, (PathBuf, Arc<recycle::Progress>)>,
    /// The files whose thumbnail is being made.
    drawing: HashSet<PathBuf>,
}

impl Listed {
    /// Forgets the list. A file that is still being deleted keeps its number, so that the
    /// page, opened again, knows it.
    fn forget(&mut self) {
        let Self {
            files, deleting, ..
        } = self;
        files.retain(|id, _| deleting.contains_key(id));
    }
}

#[derive(Default)]
pub struct History {
    /// What was last listed, which is all the page can name. Not held while a file is used.
    listed: Mutex<Listed>,
    /// Count up with each Open and Copy, so that a late one does not undo a newer one.
    opens: AtomicU64,
    copies: AtomicU64,
    /// Counts up with each large picture, so that the work on an older one stops.
    views: AtomicU64,
}

impl History {
    fn lock(&self) -> MutexGuard<'_, Listed> {
        self.listed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Counts up whenever something is put on the clipboard.
fn clipboard_changes() -> u32 {
    // SAFETY: takes no arguments.
    unsafe { GetClipboardSequenceNumber() }
}

/// Runs `work` where it may wait for Windows as long as it takes.
async fn apart<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    spawn_blocking(work)
        .await
        .map_err(|_| "SnipRecord could not finish this.".to_string())?
}

/// Whether `text` is `pattern`, where `0` stands for any digit.
fn shaped(text: &str, pattern: &str) -> bool {
    text.len() == pattern.len()
        && text.bytes().zip(pattern.bytes()).all(|(byte, wanted)| {
            if wanted == b'0' {
                byte.is_ascii_digit()
            } else {
                byte == wanted
            }
        })
}

/// Whether `stem` is a name that `names.rs` gives to a recording.
fn recording_stem(stem: &str) -> bool {
    // Without the number of a second file of the same name.
    let stem = stem
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" ("))
        .filter(|(_, number)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .map_or(stem, |(rest, _)| rest);
    shaped(stem, "SnipRecord 0000-00-00 00.00.00")
        || shaped(stem, "0000-00-00 00-00-00")
        || shaped(stem, "SnipRecord_00000000_000000")
        || stem
            .strip_prefix("recording-")
            .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether a file of that name belongs to the history: any PNG; an MP4 with a name the app
/// gives, which includes the parts left of a recording that was not finished, but not the
/// half-written result of joining them (`.mux.mp4`).
fn counts(name: &str, kind: Kind) -> bool {
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    match kind {
        Kind::Picture => extension.eq_ignore_ascii_case("png"),
        Kind::Video => {
            let stem = match stem.rsplit_once('.') {
                Some((recording, part))
                    if part == "video"
                        || part.strip_prefix("video-").is_some_and(|number| {
                            !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
                        }) =>
                {
                    recording
                }
                _ => stem,
            };
            extension.eq_ignore_ascii_case("mp4") && recording_stem(stem)
        }
    }
}

/// Whether the file is being made by the recording that writes `running`.
fn in_progress(path: &Path, running: Option<&Path>) -> bool {
    let Some(running) = running else {
        return false;
    };
    let (Some(name), Some(stem)) = (path.file_name(), running.file_stem()) else {
        return false;
    };
    let (name, stem) = (
        name.to_string_lossy().to_lowercase(),
        stem.to_string_lossy().to_lowercase(),
    );
    name.strip_prefix(&stem)
        .is_some_and(|rest| rest.starts_with('.'))
        && same_folder(path.parent(), running.parent())
}

fn same_folder(one: Option<&Path>, other: Option<&Path>) -> bool {
    match (one, other) {
        (Some(one), Some(other)) => {
            one == other
                || matches!((one.canonicalize(), other.canonicalize()), (Ok(a), Ok(b)) if a == b)
        }
        _ => false,
    }
}

/// The files of `kind` directly in `folder`, without links.
fn scan(
    folder: &Path,
    kind: Kind,
    running: Option<&Path>,
    found: &mut Vec<Found>,
) -> std::io::Result<()> {
    // With backslashes, which the shell needs.
    let folder: PathBuf = folder.components().collect();
    for entry in fs::read_dir(&folder)? {
        // One that goes while the folder is read is left out.
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !counts(&name, kind) {
            continue;
        }
        // Of the entry itself: a link is not a file here.
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let path = entry.path();
        if !metadata.is_file() || (kind == Kind::Video && in_progress(&path, running)) {
            continue;
        }
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |time| time.as_millis() as u64);
        found.push(Found {
            path,
            name,
            kind,
            modified,
            size: metadata.len(),
        });
    }
    Ok(())
}

/// Everything in `folders`, newest first. A folder named twice is read once.
fn collect(folders: &[(PathBuf, Kind)], running: Option<&Path>) -> (Vec<Found>, Vec<String>) {
    let mut found = Vec::new();
    let mut notices = Vec::new();
    let mut read: Vec<(PathBuf, Kind)> = Vec::new();
    for (folder, kind) in folders {
        let identity = folder.canonicalize().unwrap_or_else(|_| folder.clone());
        if read.contains(&(identity.clone(), *kind)) {
            continue;
        }
        read.push((identity, *kind));
        if let Err(error) = scan(folder, *kind, running, &mut found) {
            notices.push(format!(
                "Files in {} are not shown, because the folder cannot be read: {error}",
                folder.display()
            ));
        }
    }
    found.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.name.cmp(&a.name))
    });
    (found, notices)
}

/// That `path` is still a file of `kind` in one of `folders`.
fn check(
    path: &Path,
    kind: Kind,
    folders: &[PathBuf],
    running: Option<&Path>,
) -> Result<(), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| format!("{name} is no longer there, or its folder is not available."))?;
    let belongs = metadata.is_file()
        && counts(&name, kind)
        && !in_progress(path, running)
        && folders
            .iter()
            .any(|folder| same_folder(path.parent(), Some(folder)));
    if belongs {
        Ok(())
    } else {
        Err(format!("{name} is not a file of the history any more."))
    }
}

/// The folders of `kind`: the chosen one, if any, and the default one.
fn folders(app: &AppHandle, kind: Kind) -> (Vec<PathBuf>, Option<String>) {
    let mut folders: Vec<PathBuf> = chosen_folder(app, kind.folder()).into_iter().collect();
    match kind.folder().default_dir(app) {
        Ok(folder) => folders.push(folder),
        Err(error) => {
            return (
                folders,
                Some(format!("A default folder is unavailable: {error}")),
            )
        }
    }
    (folders, None)
}

fn only_main(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == MAIN {
        Ok(())
    } else {
        Err("Only the main window has the history.".into())
    }
}

/// The file listed as `id`, checked again.
fn listed(window: &WebviewWindow, app: &AppHandle, id: u64) -> Result<(PathBuf, Kind), String> {
    only_main(window)?;
    let (path, kind) = app
        .state::<History>()
        .lock()
        .files
        .get(&id)
        .cloned()
        .ok_or_else(|| "That file is not in the list. Refresh the history.".to_string())?;
    check(
        &path,
        kind,
        &folders(app, kind).0,
        recording::in_progress_path().as_deref(),
    )?;
    Ok((path, kind))
}

fn picture(window: &WebviewWindow, app: &AppHandle, id: u64) -> Result<PathBuf, String> {
    match listed(window, app, id)? {
        (path, Kind::Picture) => Ok(path),
        _ => Err("Only a picture can be opened or copied.".into()),
    }
}

#[tauri::command]
pub async fn history_list(window: WebviewWindow, app: AppHandle) -> Result<Listing, String> {
    only_main(&window)?;
    apart(move || Ok(list(&app))).await
}

fn list(app: &AppHandle) -> Listing {
    let mut wanted = Vec::new();
    let mut notices = Vec::new();
    for kind in [Kind::Picture, Kind::Video] {
        let (folders, notice) = folders(app, kind);
        wanted.extend(folders.into_iter().map(|folder| (folder, kind)));
        notices.extend(notice);
    }
    let (found, unread) = collect(&wanted, recording::in_progress_path().as_deref());
    notices.extend(unread);

    let history = app.state::<History>();
    let mut listed = history.lock();
    // A file keeps its number, so that the page need not draw it again.
    let known: HashMap<(PathBuf, Kind), u64> =
        listed.files.drain().map(|(id, file)| (file, id)).collect();
    // Also one that was not seen for a while, if it is still being deleted.
    let deleting: HashMap<PathBuf, u64> = listed
        .deleting
        .iter()
        .map(|(id, (path, _))| (path.clone(), *id))
        .collect();
    let entries = found
        .into_iter()
        .map(|file| {
            let key = (file.path, file.kind);
            let before = known.get(&key).or_else(|| deleting.get(&key.0));
            let id = before.copied().unwrap_or_else(|| {
                listed.last_id += 1;
                listed.last_id
            });
            listed.files.insert(id, key);
            Entry {
                id,
                name: file.name,
                kind: file.kind,
                modified: file.modified,
                size: file.size,
            }
        })
        .collect();
    Listing { entries, notices }
}

/// The page is gone.
#[tauri::command]
pub fn history_close(history: State<'_, History>) {
    history.views.fetch_add(1, Ordering::SeqCst);
    history.lock().forget();
}

/// The thumbnail Windows makes, without keeping it in the thumbnail cache of Windows.
fn shell_thumbnail(path: &Path, longest: u32) -> Result<RgbaImage, String> {
    let fail = |error: windows::core::Error| format!("no thumbnail: {error}");
    // SAFETY: called with COM set up; the bitmap belongs to `shared`, which outlives its
    // use, and the pixel buffer has the size the header describes.
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).map_err(fail)?;
        let cache: IThumbnailCache =
            CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER).map_err(fail)?;
        let mut shared = None;
        cache
            .GetThumbnail(
                &item,
                longest,
                WTS_EXTRACTDONOTCACHE,
                Some(&mut shared),
                None,
                None,
            )
            .map_err(fail)?;
        let shared = shared.ok_or("no thumbnail")?;
        let bitmap = shared.GetSharedBitmap().map_err(fail)?;
        let size = shared.GetSize().map_err(fail)?;
        let alpha = shared.GetFormat().map_err(fail)? == WTSAT_ARGB;
        // A handler may give more than was asked for, but not without limit.
        if !(1..=4096).contains(&size.cx) || !(1..=4096).contains(&size.cy) {
            return Err("no thumbnail: it has an impossible size".into());
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; size.cx as usize * size.cy as usize * 4];
        let screen = GetDC(None);
        let lines = GetDIBits(
            screen,
            bitmap,
            0,
            size.cy as u32,
            Some(pixels.as_mut_ptr().cast::<c_void>()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        if lines == 0 {
            return Err("no thumbnail: its pixels cannot be read".into());
        }
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
            if !alpha {
                pixel[3] = 255;
            }
        }
        RgbaImage::from_raw(size.cx as u32, size.cy as u32, pixels).ok_or("no thumbnail".into())
    }
}

/// A small PNG of the file. An error shows as a placeholder.
#[tauri::command]
pub async fn history_thumbnail(
    window: WebviewWindow,
    app: AppHandle,
    id: u64,
) -> Result<Response, String> {
    apart(move || {
        let (path, _) = listed(&window, &app, id)?;
        let history = app.state::<History>();
        // One at a time for a file, so that one Windows keeps waiting is not started again.
        // One that is only being made, as for a page closed a moment ago, is waited for.
        let began = Instant::now();
        while !history.lock().drawing.insert(path.clone()) {
            if began.elapsed() > Duration::from_secs(10) {
                return Err("The thumbnail of this file is still being made.".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
        let made = thumbnail(path.clone());
        history.lock().drawing.remove(&path);
        made
    })
    .await
}

fn thumbnail(path: PathBuf) -> Result<Response, String> {
    let attributes = fs::symlink_metadata(&path)
        .map_err(|error| error.to_string())?
        .file_attributes();
    if attributes & ONLINE_ONLY != 0 {
        return Err("The file is not on this PC.".into());
    }
    let image = on_shell_thread(move || shell_thumbnail(&path, THUMBNAIL))?;
    let mut png = Cursor::new(Vec::new());
    image
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok(Response::new(png.into_inner()))
}

/// A file that stops being read when its picture is not wanted any more.
struct Wanted<R, F>(R, F);

impl<R: Read, F: Fn() -> bool> Read for Wanted<R, F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if (self.1)() {
            self.0.read(buffer)
        } else {
            Err(io::Error::other(SUPERSEDED))
        }
    }
}

impl<R: Seek, F> Seek for Wanted<R, F> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.0.seek(position)
    }
}

/// `image` made smaller to fit in `room`, with its proportions. Never larger.
fn fitted(image: DynamicImage, room: (u32, u32)) -> DynamicImage {
    if image.width() <= room.0 && image.height() <= room.1 {
        image
    } else {
        image.thumbnail(room.0, room.1)
    }
}

/// The picture of a PNG to fit in `room`, and the size of the picture in the file.
fn large_picture(
    path: &Path,
    room: (u32, u32),
    wanted: impl Fn() -> bool,
) -> Result<(DynamicImage, (u32, u32)), String> {
    let file = fs::File::open(path).map_err(|error| format!("It cannot be read: {error}"))?;
    let reader = BufReader::new(Wanted(file, &wanted));
    // With the limit of memory that `image` sets, which pictures of the app stay within.
    let image = ImageReader::with_format(reader, ImageFormat::Png)
        .decode()
        .map_err(|error| {
            if !wanted() {
                SUPERSEDED.to_string()
            } else if matches!(error, image::ImageError::Limits(_)) {
                "This picture is too large to be shown here.".to_string()
            } else {
                format!("This picture is damaged and cannot be shown: {error}")
            }
        })?;
    let size = (image.width(), image.height());
    if !wanted() {
        return Err(SUPERSEDED.into());
    }
    Ok((fitted(image, room), size))
}

/// The width and height of the pictures of a video, or zeros if Windows does not say.
fn video_size(path: &Path) -> (u32, u32) {
    const VIDEO: GUID = GUID::from_u128(0x64440491_4c8b_11d1_8b70_080036b11a03);
    let read = || -> windows::core::Result<(u32, u32)> {
        // SAFETY: called with COM set up, and the keys outlive the calls.
        unsafe {
            let item: IShellItem2 =
                SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
            let value = |pid| item.GetUInt32(&PROPERTYKEY { fmtid: VIDEO, pid });
            Ok((value(3)?, value(4)?))
        }
    };
    read().unwrap_or_default()
}

/// The size of the file in pixels as eight bytes, then a PNG that fits in `room`.
fn view(
    path: PathBuf,
    kind: Kind,
    room: (u32, u32),
    wanted: impl Fn() -> bool,
) -> Result<Vec<u8>, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let attributes = fs::symlink_metadata(&path)
        .map_err(|_| format!("{name} is no longer there."))?
        .file_attributes();
    if attributes & ONLINE_ONLY != 0 {
        return Err(
            "This file is only in the cloud, not on this PC, so it is not shown here.".into(),
        );
    }
    let (image, (width, height)) = match kind {
        Kind::Picture => large_picture(&path, room, &wanted)?,
        Kind::Video => {
            let longest = room.0.max(room.1).clamp(THUMBNAIL, 2560);
            let (still, size) =
                on_shell_thread(move || Ok((shell_thumbnail(&path, longest), video_size(&path))))?;
            let still = still.map_err(|_| {
                "Windows has no picture of this video. It may be damaged.".to_string()
            })?;
            (fitted(still.into(), room), size)
        }
    };
    let mut answer = Cursor::new(Vec::new());
    answer.get_mut().extend(width.to_le_bytes());
    answer.get_mut().extend(height.to_le_bytes());
    answer.set_position(8);
    image
        .write_to(&mut answer, ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok(answer.into_inner())
}

/// The large picture of the file, for a pane of `width` by `height` screen pixels.
#[tauri::command]
pub async fn history_view(
    window: WebviewWindow,
    app: AppHandle,
    id: u64,
    width: u32,
    height: u32,
) -> Result<Response, String> {
    let ticket = app.state::<History>().views.fetch_add(1, Ordering::SeqCst) + 1;
    apart(move || {
        let wanted = || app.state::<History>().views.load(Ordering::SeqCst) == ticket;
        let (path, kind) = listed(&window, &app, id)?;
        if !wanted() {
            return Err(SUPERSEDED.into());
        }
        let room = (width.clamp(1, LARGEST_VIEW), height.clamp(1, LARGEST_VIEW));
        view(path, kind, room, wanted).map(Response::new)
    })
    .await
}

/// Shows the picture in the preview window, with `edit` with the editor open.
#[tauri::command]
pub async fn history_open(
    window: WebviewWindow,
    app: AppHandle,
    id: u64,
    edit: Option<bool>,
) -> Result<(), String> {
    let ticket = app.state::<History>().opens.fetch_add(1, Ordering::SeqCst) + 1;
    let captures = preview::captures_shown();
    apart(move || {
        let path = picture(&window, &app, id)?;
        // A late one does not replace what was asked to be opened, or captured, since.
        preview::open_saved(&app, &path, edit.unwrap_or(false), || {
            app.state::<History>().opens.load(Ordering::SeqCst) == ticket
                && preview::captures_shown() == captures
        })
    })
    .await
}

#[tauri::command]
pub async fn history_copy(window: WebviewWindow, app: AppHandle, id: u64) -> Result<(), String> {
    let ticket = app.state::<History>().copies.fetch_add(1, Ordering::SeqCst) + 1;
    let (began, clipboard) = (Instant::now(), clipboard_changes());
    apart(move || {
        capture::copy_file(&picture(&window, &app, id)?, || {
            app.state::<History>().copies.load(Ordering::SeqCst) == ticket
                // After a long wait, what was copied elsewhere meanwhile is kept.
                && (began.elapsed() < Duration::from_secs(2) || clipboard_changes() == clipboard)
        })
    })
    .await
}

#[tauri::command]
pub async fn history_reveal(window: WebviewWindow, app: AppHandle, id: u64) -> Result<(), String> {
    apart(move || preview::reveal(&listed(&window, &app, id)?.0)).await
}

/// The video in the program Windows opens it with.
#[tauri::command]
pub async fn history_play(window: WebviewWindow, app: AppHandle, id: u64) -> Result<(), String> {
    apart(move || {
        let (path, Kind::Video) = listed(&window, &app, id)? else {
            return Err("Only a video can be played.".into());
        };
        let target = HSTRING::from(path.as_os_str());
        on_shell_thread(move || {
            // SAFETY: every pointer is valid for the call.
            let result =
                unsafe { ShellExecuteW(None, PCWSTR::null(), &target, None, None, SW_SHOWNORMAL) };
            if result.0 as usize > 32 {
                Ok(())
            } else {
                Err("Windows could not play the file. Is there a program for MP4 videos?".into())
            }
        })
    })
    .await
}

/// To the Recycle Bin, after the page has asked. Never deleted in any other way.
#[tauri::command]
pub async fn history_delete(window: WebviewWindow, app: AppHandle, id: u64) -> Result<(), String> {
    only_main(&window)?;
    apart(move || {
        let history = app.state::<History>();
        let progress = Arc::new(recycle::Progress::default());
        // Noted before the file is touched, so that Cancel works however long Windows takes.
        {
            let mut listed = history.lock();
            let Some((path, _)) = listed.files.get(&id).cloned() else {
                return Err("That file is not in the list. Refresh the history.".into());
            };
            if listed.deleting.values().any(|(other, _)| *other == path) {
                return Err("An earlier Delete of this file is still waiting for Windows.".into());
            }
            listed.deleting.insert(id, (path, progress.clone()));
        }
        let deleted = listed(&window, &app, id)
            .and_then(|(path, _)| on_shell_thread(move || recycle::recycle(&path, progress)));
        let mut listed = history.lock();
        listed.deleting.remove(&id);
        if deleted.is_ok() {
            listed.files.remove(&id);
        }
        deleted
    })
    .await
}

/// Cancels a deletion that Windows has not started. False if it is too late for that.
#[tauri::command]
pub fn history_cancel_delete(
    window: WebviewWindow,
    history: State<'_, History>,
    id: u64,
) -> Result<bool, String> {
    only_main(&window)?;
    let listed = history.lock();
    Ok(listed
        .deleting
        .get(&id)
        .is_some_and(|(_, progress)| progress.cancel()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::Command,
        time::{Duration, SystemTime},
    };

    fn scratch(name: &str) -> PathBuf {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-history-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// A file last changed `age` seconds ago.
    fn made(folder: &Path, name: &str, age: u64) -> PathBuf {
        let path = folder.join(name);
        fs::write(&path, b"x").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
        path
    }

    fn names(found: &[Found]) -> Vec<&str> {
        found.iter().map(|file| file.name.as_str()).collect()
    }

    #[test]
    fn any_png_is_a_picture_and_only_the_apps_names_are_videos() {
        for name in ["a.png", "B.PNG", "ภาพ หน้าจอ.png", "snip-1 (edited).png"] {
            assert!(counts(name, Kind::Picture), "{name}");
        }
        for name in ["a.jpg", "png", "a.png.tmp", "a.mp4"] {
            assert!(!counts(name, Kind::Picture), "{name}");
        }
        for name in [
            "SnipRecord 2026-12-25 21.04.33.mp4",
            "SnipRecord 2026-12-25 21.04.33 (2).MP4",
            "2026-12-25 21-04-33.mp4",
            "SnipRecord_20261225_210433.mp4",
            "recording-1786360141427.mp4",
            // What is left when a recording was not finished.
            "recording-1.video.mp4",
            "SnipRecord 2026-12-25 21.04.33 (3).video-2.mp4",
        ] {
            assert!(counts(name, Kind::Video), "{name}");
        }
        for name in [
            "holiday.mp4",
            "recording-.mp4",
            "recording-12a.mp4",
            "SnipRecord 2026-12-25.mp4",
            "SnipRecord 2026-12-25 21.04.33 copy.mp4",
            "recording-1.mux.mp4",
            "recording-1.video-.mp4",
            "recording-1.m4a",
            "recording-1.parts.txt",
            "ฟฟฟฟฟฟฟฟฟฟ.mp4",
        ] {
            assert!(!counts(name, Kind::Video), "{name}");
        }
    }

    #[test]
    fn the_list_is_newest_first_without_subfolders_and_reads_a_folder_once() {
        let folder = scratch("order");
        made(&folder, "old.png", 300);
        made(&folder, "new.png", 10);
        made(&folder, "recording-5.mp4", 100);
        made(&folder, "other.mp4", 100);
        fs::create_dir(folder.join("sub.png")).unwrap();
        made(&folder.join("sub.png"), "inside.png", 1);
        let wanted = [
            (folder.clone(), Kind::Picture),
            (folder.join("."), Kind::Picture),
            (folder.clone(), Kind::Video),
            (folder.join("missing"), Kind::Picture),
        ];
        let (found, notices) = collect(&wanted, None);
        assert_eq!(names(&found), ["new.png", "recording-5.mp4", "old.png"]);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("missing"));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_files_of_a_running_recording_are_left_out() {
        let folder = scratch("running");
        let running = folder.join("SnipRecord 2026-12-25 21.04.33.mp4");
        for name in [
            "SnipRecord 2026-12-25 21.04.33.mp4",
            "SnipRecord 2026-12-25 21.04.33.video.mp4",
            "SnipRecord 2026-12-25 21.04.33.video-2.mp4",
            "SnipRecord 2026-12-25 21.04.33 (2).mp4",
        ] {
            made(&folder, name, 1);
        }
        let wanted = [(folder.clone(), Kind::Video)];
        let (found, _) = collect(&wanted, Some(&running));
        assert_eq!(names(&found), ["SnipRecord 2026-12-25 21.04.33 (2).mp4"]);
        assert_eq!(collect(&wanted, None).0.len(), 4);
        let allowed = [folder.clone()];
        assert!(check(&running, Kind::Video, &allowed, Some(&running)).is_err());
        assert!(check(&running, Kind::Video, &allowed, None).is_ok());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_path_outside_the_folders_or_of_another_kind_is_refused() {
        let folder = scratch("refused");
        let inside = folder.join("in");
        fs::create_dir_all(inside.join("sub")).unwrap();
        let allowed = [inside.clone()];
        let good = made(&inside, "a.png", 1);
        assert!(check(&good, Kind::Picture, &allowed, None).is_ok());
        assert!(check(&good, Kind::Video, &allowed, None).is_err());
        for refused in [
            made(&folder, "outside.png", 1),
            made(&inside.join("sub"), "deeper.png", 1),
            made(&inside, "a.txt", 1),
            inside.join("..").join("outside.png"),
            inside.join("sub"),
            inside.join("gone.png"),
        ] {
            assert!(
                check(&refused, Kind::Picture, &allowed, None).is_err(),
                "{}",
                refused.display()
            );
        }
        // No folder is allowed any more, as after another one was chosen.
        assert!(check(&good, Kind::Picture, &[], None).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_large_picture_fits_the_pane_and_is_never_made_larger() {
        let folder = scratch("view");
        let path = folder.join("tall.png");
        RgbaImage::from_pixel(40, 3000, image::Rgba([1, 2, 3, 255]))
            .save(&path)
            .unwrap();
        let answer = view(path.clone(), Kind::Picture, (500, 300), || true).unwrap();
        assert_eq!(answer[..4], 40u32.to_le_bytes());
        assert_eq!(answer[4..8], 3000u32.to_le_bytes());
        let shown = image::load_from_memory(&answer[8..]).unwrap();
        assert_eq!((shown.width(), shown.height()), (4, 300));
        let (whole, _) = large_picture(&path, (500, 4000), || true).unwrap();
        assert_eq!((whole.width(), whole.height()), (40, 3000));
        assert_eq!(
            view(path.clone(), Kind::Picture, (500, 300), || false),
            Err(SUPERSEDED.to_string())
        );
        fs::write(&path, b"not a picture").unwrap();
        let damaged = view(path.clone(), Kind::Picture, (500, 300), || true).unwrap_err();
        assert!(damaged.contains("damaged"), "{damaged}");
        fs::remove_file(&path).unwrap();
        let gone = view(path, Kind::Picture, (500, 300), || true).unwrap_err();
        assert!(gone.contains("no longer there"), "{gone}");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_closed_page_keeps_only_the_numbers_of_files_being_deleted() {
        let mut listed = Listed::default();
        listed.files.insert(1, ("a.png".into(), Kind::Picture));
        listed.files.insert(2, ("b.png".into(), Kind::Picture));
        listed.deleting.insert(2, ("b.png".into(), Arc::default()));
        listed.forget();
        assert_eq!(listed.files.keys().collect::<Vec<_>>(), [&2]);
    }

    #[test]
    fn links_are_neither_listed_nor_used() {
        let folder = scratch("links");
        let inside = folder.join("in");
        let elsewhere = folder.join("elsewhere");
        fs::create_dir_all(&inside).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        let target = made(&elsewhere, "secret.png", 1);
        let allowed = [inside.clone()];

        // A junction needs no rights, unlike a link to a file.
        let junction = inside.join("junction.png");
        let made_junction = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&junction)
            .arg(&elsewhere)
            .output()
            .unwrap();
        assert!(made_junction.status.success());
        assert!(check(&junction, Kind::Picture, &allowed, None).is_err());
        assert!(check(&junction.join("secret.png"), Kind::Picture, &allowed, None).is_err());

        let link = inside.join("link.png");
        match std::os::windows::fs::symlink_file(&target, &link) {
            Ok(()) => assert!(check(&link, Kind::Picture, &allowed, None).is_err()),
            Err(error) => eprintln!("A link to a file could not be made, so not tested: {error}"),
        }
        assert!(collect(&[(inside.clone(), Kind::Picture)], None)
            .0
            .is_empty());
        fs::remove_dir(&junction).unwrap();
        assert!(target.is_file());
        fs::remove_dir_all(folder).unwrap();
    }
}
