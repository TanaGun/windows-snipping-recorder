use std::{
    ffi::OsString,
    fs::File,
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use tauri::AppHandle;

use crate::{cache_dir, recordings_dir, timestamp};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const START_CHECK: Duration = Duration::from_millis(500);
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
/// Longer than any start or stop can take.
const EXIT_WAIT: Duration = Duration::from_secs(20);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingCapability {
    pub available: bool,
    pub message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingResult {
    pub path: String,
}

struct ActiveRecording {
    child: Child,
    path: PathBuf,
    log: PathBuf,
}

enum RecordingState {
    Idle,
    /// Starting or stopping; the lock is released while that happens.
    Busy,
    Active(ActiveRecording),
}

static STATE: Mutex<RecordingState> = Mutex::new(RecordingState::Idle);
static SETTLED: Condvar = Condvar::new();

fn lock_state() -> MutexGuard<'static, RecordingState> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn set_state(state: RecordingState) {
    *lock_state() = state;
    SETTLED.notify_all();
}

fn ffmpeg() -> Command {
    let mut command = Command::new("ffmpeg");
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

fn check_ffmpeg() -> Result<(), String> {
    let status = ffmpeg()
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match status {
        Ok(status) if status.success() => Ok(()),
        _ => Err("FFmpeg was not found on PATH. Install FFmpeg, then restart SnipRecord.".into()),
    }
}

fn recording_args(output: &Path) -> Vec<OsString> {
    let options = [
        "-y",
        // Keeps the progress counter from growing the log file.
        "-nostats",
        "-f",
        "gdigrab",
        "-framerate",
        "30",
        "-draw_mouse",
        "1",
        "-i",
        "desktop",
        // yuv420p needs even dimensions.
        "-vf",
        "crop=trunc(iw/2)*2:trunc(ih/2)*2",
        "-c:v",
        "libx264",
        "-preset",
        "veryfast",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
    ];
    let mut args: Vec<OsString> = options.iter().map(OsString::from).collect();
    args.push(output.into());
    args
}

fn log_tail(log: &str, lines: usize) -> String {
    let all: Vec<&str> = log
        .split(['\n', '\r'])
        .filter(|line| !line.trim().is_empty())
        .collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

fn with_log(message: &str, log: &Path) -> String {
    let text = std::fs::read(log).unwrap_or_default();
    let tail = log_tail(&String::from_utf8_lossy(&text), 5);
    if tail.is_empty() {
        message.to_string()
    } else {
        format!("{message}\n{tail}")
    }
}

/// `Ok(None)` means the child was still running when the timeout expired.
fn wait_bounded(child: &mut Child, timeout: Duration) -> std::io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_recording(app: &AppHandle) -> Result<ActiveRecording, String> {
    check_ffmpeg()?;
    let path = recordings_dir(app)?.join(format!("recording-{}.mp4", timestamp()));
    let log = cache_dir(app)?.join("ffmpeg-recording.log");
    let stderr =
        File::create(&log).map_err(|error| format!("Could not create the FFmpeg log: {error}"))?;
    let mut child = ffmpeg()
        .args(recording_args(&path))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .map_err(|error| format!("Could not start FFmpeg recording: {error}"))?;
    thread::sleep(START_CHECK);
    match child.try_wait() {
        Ok(None) => Ok(ActiveRecording { child, path, log }),
        Ok(Some(_)) => Err(with_log("FFmpeg stopped immediately.", &log)),
        Err(error) => {
            kill(&mut child);
            Err(format!("Could not check FFmpeg: {error}"))
        }
    }
}

/// Ask FFmpeg to finish the file, never waiting longer than `STOP_TIMEOUT`.
fn finalize(mut recording: ActiveRecording) -> Result<RecordingResult, String> {
    // A failed write means FFmpeg has already exited; the status below reports that.
    if let Some(mut stdin) = recording.child.stdin.take() {
        let _ = stdin.write_all(b"q\n");
    }
    match wait_bounded(&mut recording.child, STOP_TIMEOUT) {
        Ok(Some(status)) if status.success() && recording.path.is_file() => Ok(RecordingResult {
            path: recording.path.to_string_lossy().to_string(),
        }),
        Ok(Some(_)) => Err(with_log(
            "FFmpeg failed. The recording may be missing or incomplete.",
            &recording.log,
        )),
        Ok(None) => {
            kill(&mut recording.child);
            Err(with_log(
                "FFmpeg did not stop in time and was ended. The file may be incomplete.",
                &recording.log,
            ))
        }
        Err(error) => {
            kill(&mut recording.child);
            Err(format!(
                "Could not finalize recording: {error}. The file may be incomplete."
            ))
        }
    }
}

#[tauri::command(async)]
pub fn start_screen_recording(app: AppHandle) -> Result<RecordingResult, String> {
    {
        let mut state = lock_state();
        match *state {
            RecordingState::Idle => *state = RecordingState::Busy,
            RecordingState::Busy => return Err("Recording is still starting or stopping.".into()),
            RecordingState::Active(_) => return Err("A recording is already in progress.".into()),
        }
    }
    match spawn_recording(&app) {
        Ok(recording) => {
            let path = recording.path.to_string_lossy().to_string();
            set_state(RecordingState::Active(recording));
            Ok(RecordingResult { path })
        }
        Err(error) => {
            set_state(RecordingState::Idle);
            Err(error)
        }
    }
}

#[tauri::command(async)]
pub fn stop_screen_recording() -> Result<RecordingResult, String> {
    let recording = {
        let mut state = lock_state();
        match std::mem::replace(&mut *state, RecordingState::Busy) {
            RecordingState::Active(recording) => recording,
            other => {
                *state = other;
                return Err("No recording is currently running.".into());
            }
        }
    };
    let result = finalize(recording);
    set_state(RecordingState::Idle);
    result
}

/// Called while the app exits, so that the MP4 is not left unfinished.
pub(crate) fn finalize_on_exit() {
    let (mut state, _) = SETTLED
        .wait_timeout_while(lock_state(), EXIT_WAIT, |state| {
            matches!(state, RecordingState::Busy)
        })
        .unwrap_or_else(PoisonError::into_inner);
    let previous = std::mem::replace(&mut *state, RecordingState::Idle);
    drop(state);
    if let RecordingState::Active(recording) = previous {
        if let Err(error) = finalize(recording) {
            eprintln!("{error}");
        }
    }
}

#[tauri::command]
pub fn recording_capability() -> RecordingCapability {
    RecordingCapability {
        available: true,
        message: "MP4 screen recording is available locally. System audio and microphone are not yet available in this build.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    #[test]
    fn ffmpeg_arguments_record_the_desktop_with_even_dimensions() {
        let args = recording_args(Path::new("out.mp4"));
        let expected = [
            "-y",
            "-nostats",
            "-f",
            "gdigrab",
            "-framerate",
            "30",
            "-draw_mouse",
            "1",
            "-i",
            "desktop",
            "-vf",
            "crop=trunc(iw/2)*2:trunc(ih/2)*2",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "out.mp4",
        ];
        assert_eq!(args, expected.map(OsString::from));
    }

    #[test]
    fn log_tail_keeps_the_last_non_empty_lines() {
        assert_eq!(log_tail("a\nb\r\n\r\nc\rd\n\n", 3), "b\nc\nd");
        assert_eq!(log_tail("", 3), "");
    }

    // `cmd /C pause` blocks until it reads a key from stdin, like FFmpeg waiting for `q`.
    fn waiting_child() -> Child {
        Command::new("cmd")
            .args(["/C", "pause"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn bounded_wait_returns_the_status_of_a_child_that_stops() {
        let mut child = waiting_child();
        child.stdin.take().unwrap().write_all(b"q\n").unwrap();
        let status = wait_bounded(&mut child, Duration::from_secs(10)).unwrap();
        assert!(status.is_some());
    }

    #[test]
    fn bounded_wait_gives_up_on_a_child_that_does_not_stop() {
        let mut child = waiting_child();
        let status = wait_bounded(&mut child, Duration::from_millis(200)).unwrap();
        assert!(status.is_none());
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn recording_is_honestly_reported_as_available_without_audio() {
        let capability = recording_capability();
        assert!(capability.available);
        assert!(capability
            .message
            .contains("System audio and microphone are not yet available"));
    }
}
