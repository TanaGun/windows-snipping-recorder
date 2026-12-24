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

use crate::{
    audio::{self, Report, SourceKind},
    cache_dir, recordings_dir, timestamp,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const START_CHECK: Duration = Duration::from_millis(500);
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
/// Longer than a start, or a stop without the mux, can take.
const BUSY_WAIT: Duration = Duration::from_secs(60);
const DURATION_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a running recording is checked for FFmpeg having exited by itself.
const WATCH_INTERVAL: Duration = Duration::from_millis(200);
/// How long after spawning FFmpeg the first frame is assumed to be, if its log has no time.
const ASSUMED_VIDEO_DELAY: f64 = 0.2;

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
    pub warnings: Vec<String>,
}

struct ActiveRecording {
    child: Child,
    /// What FFmpeg writes: a fragmented MP4, readable even if FFmpeg dies. Stopping turns
    /// it into `path`, adding the audio if there is any.
    video: PathBuf,
    path: PathBuf,
    log: PathBuf,
    cache: PathBuf,
    spawned_unix: f64,
    audio: Option<audio::Session>,
}

enum RecordingState {
    Idle,
    /// Starting or stopping; the lock is released while that happens.
    Busy {
        /// The time by which that work should be over.
        until: Instant,
        /// Nobody asked for this stop: FFmpeg exited by itself.
        unprompted: bool,
    },
    Active(Box<ActiveRecording>),
    /// A recording that ended by itself, until the UI collects what happened.
    Ended(Result<RecordingResult, String>),
}

fn busy(unprompted: bool) -> RecordingState {
    RecordingState::Busy {
        until: Instant::now() + BUSY_WAIT,
        unprompted,
    }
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

/// Moves the deadline of the work in progress, if the state says there is one.
fn extend_busy(duration: Duration) {
    if let RecordingState::Busy { until, .. } = &mut *lock_state() {
        *until = Instant::now() + duration;
    }
}

/// Releases the lock while waiting for work that matches `wanted` to end or be overdue.
fn wait_while_busy(
    mut state: MutexGuard<'static, RecordingState>,
    wanted: fn(bool) -> bool,
) -> MutexGuard<'static, RecordingState> {
    while let RecordingState::Busy { until, unprompted } = *state {
        let left = until.checked_duration_since(Instant::now());
        let Some(left) = left.filter(|_| wanted(unprompted)) else {
            break;
        };
        state = SETTLED
            .wait_timeout(state, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
    state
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
        // Fragments of one second, written out at once: what was recorded survives if
        // FFmpeg is ended. Stopping rewrites the file as an ordinary MP4.
        "-movflags",
        "+frag_keyframe+empty_moov+default_base_moof",
        "-frag_duration",
        "1000000",
        "-flush_packets",
        "1",
    ];
    let mut args: Vec<OsString> = options.iter().map(OsString::from).collect();
    args.push(output.into());
    args
}

/// The wall-clock time of the first frame, which gdigrab reports as the input start time.
fn parse_video_start(log: &str) -> Option<f64> {
    let input = &log[log.find("Input #0, gdigrab")?..];
    let value = input.split_once("start: ")?.1.split(',').next()?;
    let seconds: f64 = value.trim().parse().ok()?;
    // Anything this small is not a time since 1970.
    (seconds.is_finite() && seconds > 1e9).then_some(seconds)
}

/// The `Duration: HH:MM:SS.ss` that `ffmpeg -i` prints for a file.
fn parse_duration(log: &str) -> Option<f64> {
    let value = log.split_once("Duration: ")?.1.split(',').next()?;
    let mut parts = value.trim().split(':');
    let hours: f64 = parts.next()?.parse().ok()?;
    let minutes: f64 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    Some(hours * 3600.0 + minutes * 60.0 + seconds)
}

/// Copies the video and adds the PCM inputs, starting `offset` seconds into them (the time
/// between the start of the audio and the first video frame), for exactly `duration` seconds.
/// Without audio the video is only copied; without a video only the sound is written.
fn mux_args(
    video: Option<&Path>,
    audio: &[PathBuf],
    offset: f64,
    duration: f64,
    output: &Path,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-y", "-nostdin", "-nostats"].map(OsString::from).into();
    if let Some(video) = video {
        args.push("-i".into());
        args.push(video.into());
    }
    let first_audio = usize::from(video.is_some());
    let mut filter = String::new();
    for (index, input) in audio.iter().enumerate() {
        args.extend(["-f", "f32le", "-ar"].map(OsString::from));
        args.push(audio::SAMPLE_RATE.to_string().into());
        args.push("-ac".into());
        args.push(audio::CHANNELS.to_string().into());
        args.push("-i".into());
        args.push(input.into());
        let align = if offset >= 0.0 {
            format!("atrim=start={offset:.6},asetpts=PTS-STARTPTS")
        } else {
            format!("adelay=delays={:.0}:all=1", -offset * 1000.0)
        };
        filter.push_str(&format!("[{}:a]{align}[a{index}];", index + first_audio));
    }
    if audio.len() > 1 {
        for index in 0..audio.len() {
            filter.push_str(&format!("[a{index}]"));
        }
        filter.push_str(&format!(
            "amix=inputs={}:duration=longest:normalize=0,alimiter=limit=0.95:level=false,",
            audio.len()
        ));
    } else {
        filter.push_str("[a0]");
    }
    filter.push_str(&format!(
        "apad=whole_dur={duration:.6},atrim=duration={duration:.6}[a]"
    ));
    if !audio.is_empty() {
        args.push("-filter_complex".into());
        args.push(filter.into());
    }
    if video.is_some() {
        args.extend(["-map", "0:v:0", "-c:v", "copy"].map(OsString::from));
    }
    if !audio.is_empty() {
        args.extend(["-map", "[a]", "-c:a", "aac", "-b:a", "192k"].map(OsString::from));
    }
    args.extend(["-movflags", "+faststart"].map(OsString::from));
    args.push(output.into());
    args
}

/// A minute, plus as long as the recording itself: far more than copying and encoding need.
fn mux_timeout(duration: f64) -> Duration {
    Duration::from_secs(60) + Duration::from_secs(duration.max(0.0).ceil() as u64)
}

fn audio_warnings(reports: &[Report]) -> Vec<String> {
    reports
        .iter()
        .filter_map(|report| match &report.error {
            Some(error) => Some(error.message(report.kind)),
            None => report
                .is_silent()
                .then(|| format!("No sound was detected from the {}.", report.kind.label())),
        })
        .collect()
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

fn spawn_recording(
    app: &AppHandle,
    system_audio: bool,
    microphone: bool,
) -> Result<ActiveRecording, String> {
    check_ffmpeg()?;
    let cache = cache_dir(app)?;
    audio::remove_stale_files(&cache);
    let id = timestamp();
    let recordings = recordings_dir(app)?;
    let path = recordings.join(format!("recording-{id}.mp4"));
    let log = cache.join("ffmpeg-recording.log");
    let stderr =
        File::create(&log).map_err(|error| format!("Could not create the FFmpeg log: {error}"))?;
    let kinds: Vec<SourceKind> = [
        (system_audio, SourceKind::System),
        (microphone, SourceKind::Microphone),
    ]
    .into_iter()
    .filter_map(|(wanted, kind)| wanted.then_some(kind))
    .collect();
    // Every device opens before FFmpeg starts, so a failure here starts nothing. Dropping
    // the session on a later error stops the devices and removes their files.
    let audio = if kinds.is_empty() {
        None
    } else {
        Some(audio::Session::start(&kinds, &cache, &id)?)
    };
    // Never the final name: finishing writes `path` from this file and then removes it.
    let video = recordings.join(format!("recording-{id}.video.mp4"));
    let spawned_unix = audio::unix_now();
    let mut child = ffmpeg()
        .args(recording_args(&video))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .map_err(|error| format!("Could not start FFmpeg recording: {error}"))?;
    thread::sleep(START_CHECK);
    let failure = match child.try_wait() {
        Ok(None) => {
            return Ok(ActiveRecording {
                child,
                video,
                path,
                log,
                cache,
                spawned_unix,
                audio,
            })
        }
        Ok(Some(_)) => with_log("FFmpeg stopped immediately.", &log),
        Err(error) => {
            kill(&mut child);
            format!("Could not check FFmpeg: {error}")
        }
    };
    let _ = std::fs::remove_file(&video);
    Err(failure)
}

/// Ask FFmpeg to finish the video, never waiting longer than `STOP_TIMEOUT`.
fn stop_video(recording: &mut ActiveRecording) -> Result<(), String> {
    if let Ok(Some(_)) = recording.child.try_wait() {
        return Err("FFmpeg stopped unexpectedly, so the recording ended early.".into());
    }
    // A failed write means FFmpeg has just exited; the status below reports that.
    if let Some(mut stdin) = recording.child.stdin.take() {
        let _ = stdin.write_all(b"q\n");
    }
    match wait_bounded(&mut recording.child, STOP_TIMEOUT) {
        Ok(Some(status)) if status.success() && recording.video.is_file() => Ok(()),
        Ok(Some(_)) => Err("FFmpeg failed, so the recording may be incomplete.".into()),
        Ok(None) => {
            kill(&mut recording.child);
            Err("FFmpeg did not stop in time and was ended.".into())
        }
        Err(error) => {
            kill(&mut recording.child);
            Err(format!("Could not finalize recording: {error}."))
        }
    }
}

/// Runs FFmpeg with its messages in `log`. `None` means it could not run or took too long.
fn run_logged(args: &[OsString], log: &Path, timeout: Duration) -> Option<ExitStatus> {
    let stderr = File::create(log).ok()?;
    let mut child = ffmpeg()
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .ok()?;
    match wait_bounded(&mut child, timeout) {
        Ok(Some(status)) => Some(status),
        _ => {
            kill(&mut child);
            None
        }
    }
}

fn read_log(log: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(log).unwrap_or_default()).into_owned()
}

/// The length of the video, and what FFmpeg said about the file. No length means that it
/// holds nothing that can be played, or that it could not be examined.
fn examine(recording: &ActiveRecording) -> (Option<f64>, String) {
    let log = recording.cache.join("ffmpeg-mux.log");
    // Without an output, FFmpeg only describes the input, then exits with an error.
    let probe = [
        OsString::from("-hide_banner"),
        "-i".into(),
        recording.video.clone().into(),
    ];
    // An old log must not be read if FFmpeg cannot run now.
    let _ = std::fs::remove_file(&log);
    run_logged(&probe, &log, DURATION_TIMEOUT);
    let text = read_log(&log);
    (parse_duration(&text).filter(|seconds| *seconds > 0.0), text)
}

/// Runs the last FFmpeg step. The error says why there is no `output`.
fn write_output(
    recording: &ActiveRecording,
    args: &[OsString],
    duration: f64,
    output: &Path,
) -> Result<(), String> {
    let log = recording.cache.join("ffmpeg-mux.log");
    let timeout = mux_timeout(duration);
    extend_busy(timeout + BUSY_WAIT);
    match run_logged(args, &log, timeout) {
        Some(status) if status.success() && output.is_file() => Ok(()),
        Some(_) => Err(with_log("FFmpeg could not write the finished file.", &log)),
        None => Err("writing the finished file took too long.".into()),
    }
}

/// Gives the video its final name. It is returned under its old name if that fails.
fn keep_video(video: &Path, path: &Path) -> PathBuf {
    if std::fs::rename(video, path).is_ok() {
        path.to_path_buf()
    } else {
        video.to_path_buf()
    }
}

/// Turns the video into the finished recording, with the audio if there is any. The video
/// is never lost: if this fails it is kept as it is, and a warning says why.
fn complete(
    recording: &ActiveRecording,
    reports: &[Report],
    origin_unix: f64,
    stopped_unix: f64,
    duration: Option<f64>,
    warnings: &mut Vec<String>,
) -> PathBuf {
    let mixed = recording.path.with_extension("mux.mp4");
    let written = duration
        .ok_or_else(|| "the length of the video could not be read.".to_string())
        .and_then(|duration| {
            let mut offset = 0.0;
            if !reports.is_empty() {
                let start = parse_video_start(&read_log(&recording.log)).unwrap_or_else(|| {
                    warnings.push(
                        "The start time of the video was not reported, so sound may be out of sync."
                            .into(),
                    );
                    // The last frame was taken about when FFmpeg was told to stop.
                    (stopped_unix - duration).max(recording.spawned_unix + ASSUMED_VIDEO_DELAY)
                });
                offset = start - origin_unix;
            }
            let inputs: Vec<PathBuf> = reports.iter().map(|report| report.path.clone()).collect();
            let args = mux_args(Some(&recording.video), &inputs, offset, duration, &mixed);
            write_output(recording, &args, duration, &mixed)
        })
        .and_then(|()| {
            std::fs::rename(&mixed, &recording.path)
                .map_err(|error| format!("the finished file could not be renamed: {error}"))
        });
    match written {
        Ok(()) => {
            let _ = std::fs::remove_file(&recording.video);
            recording.path.clone()
        }
        Err(error) => {
            let _ = std::fs::remove_file(&mixed);
            let sound = if reports.is_empty() {
                ""
            } else {
                "This recording has no sound. "
            };
            warnings.insert(0, format!("{sound}The video was saved, but {error}"));
            keep_video(&recording.video, &recording.path)
        }
    }
}

/// For a video that cannot be used: keeps the sound on its own.
fn save_sound(recording: &ActiveRecording, reports: &[Report]) -> Option<PathBuf> {
    let frames = reports.iter().map(|report| report.frames).max()?;
    if frames == 0 {
        return None;
    }
    let duration = frames as f64 / f64::from(audio::SAMPLE_RATE);
    let inputs: Vec<PathBuf> = reports.iter().map(|report| report.path.clone()).collect();
    let output = recording.path.with_extension("m4a");
    let args = mux_args(None, &inputs, 0.0, duration, &output);
    if write_output(recording, &args, duration, &output).is_ok() {
        Some(output)
    } else {
        let _ = std::fs::remove_file(&output);
        None
    }
}

fn finalize(mut recording: ActiveRecording) -> Result<RecordingResult, String> {
    let stopped_unix = audio::unix_now();
    let stopped = stop_video(&mut recording);
    // The session is kept until the end: dropping it deletes the PCM files.
    let mut session = recording.audio.take();
    let reports = session
        .as_mut()
        .map(audio::Session::stop)
        .unwrap_or_default();
    let origin_unix = session.as_ref().map_or(0.0, |session| session.origin_unix);
    let (duration, examined) = examine(&recording);
    if let (Err(error), None) = (&stopped, duration) {
        let mut message = format!("{error}\nThe video was not saved: ");
        // Only a file that FFmpeg has positively found to be empty is deleted.
        let empty = ["moov atom not found", "Duration: N/A"]
            .iter()
            .any(|sign| examined.contains(sign));
        if empty && std::fs::remove_file(&recording.video).is_ok() {
            message.push_str("nothing playable had been written.");
        } else {
            message.push_str(&format!("{} could not be read.", recording.video.display()));
        }
        if let Some(sound) = save_sound(&recording, &reports) {
            message.push_str(&format!("\nThe sound was saved to {}", sound.display()));
        }
        return Err(with_log(&message, &recording.log));
    }
    let mut warnings = audio_warnings(&reports);
    let path = complete(
        &recording,
        &reports,
        origin_unix,
        stopped_unix,
        duration,
        &mut warnings,
    );
    match stopped {
        Ok(()) => Ok(RecordingResult {
            path: path.to_string_lossy().to_string(),
            warnings,
        }),
        Err(error) => {
            let mut message = format!(
                "{error}\nThe part recorded before that was saved to {}",
                path.display()
            );
            for warning in warnings {
                message.push('\n');
                message.push_str(&warning);
            }
            Err(with_log(&message, &recording.log))
        }
    }
}

/// Finalizes the recording writing `path` if its FFmpeg exits without being asked to.
fn watch(path: PathBuf) {
    loop {
        thread::sleep(WATCH_INTERVAL);
        let mut state = lock_state();
        match &mut *state {
            RecordingState::Active(recording) if recording.path == path => {
                if matches!(recording.child.try_wait(), Ok(None)) {
                    continue;
                }
            }
            // Someone else is stopping it, or has done so.
            _ => return,
        }
        // Taking the recording out of the state makes this the only path that finalizes it.
        if let RecordingState::Active(recording) = std::mem::replace(&mut *state, busy(true)) {
            drop(state);
            let outcome = finalize(*recording);
            set_state(RecordingState::Ended(outcome));
        }
        return;
    }
}

#[tauri::command(async)]
pub fn start_screen_recording(
    app: AppHandle,
    system_audio: bool,
    microphone: bool,
) -> Result<RecordingResult, String> {
    {
        let mut state = lock_state();
        match *state {
            RecordingState::Idle | RecordingState::Ended(_) => *state = busy(false),
            RecordingState::Busy { .. } => {
                return Err("Recording is still starting or stopping.".into())
            }
            RecordingState::Active(_) => return Err("A recording is already in progress.".into()),
        }
    }
    match spawn_recording(&app, system_audio, microphone) {
        Ok(recording) => {
            let watched = recording.path.clone();
            let path = watched.to_string_lossy().to_string();
            set_state(RecordingState::Active(Box::new(recording)));
            thread::spawn(move || watch(watched));
            Ok(RecordingResult {
                path,
                warnings: Vec::new(),
            })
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
        // A recording that is ending by itself is waited for, then reported.
        let mut state = wait_while_busy(lock_state(), |unprompted| unprompted);
        match std::mem::replace(&mut *state, busy(false)) {
            RecordingState::Active(recording) => *recording,
            RecordingState::Ended(outcome) => {
                *state = RecordingState::Idle;
                return outcome;
            }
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
    // Another thread may be saving; the time it needs depends on the recording.
    let mut state = wait_while_busy(lock_state(), |_| true);
    let previous = std::mem::replace(&mut *state, RecordingState::Idle);
    drop(state);
    // A recording that ended by itself may not have been collected by the UI yet.
    let outcome = match previous {
        RecordingState::Active(recording) => finalize(*recording),
        RecordingState::Ended(outcome) => outcome,
        _ => return,
    };
    match outcome {
        Ok(result) => result
            .warnings
            .iter()
            .for_each(|warning| eprintln!("{warning}")),
        Err(error) => eprintln!("{error}"),
    }
}

/// False once a recording has ended by itself; `stop_screen_recording` then says why.
#[tauri::command]
pub fn recording_running() -> bool {
    matches!(*lock_state(), RecordingState::Active(_))
}

#[tauri::command]
pub fn recording_capability() -> RecordingCapability {
    RecordingCapability {
        available: true,
        message:
            "MP4 screen recording is available locally, with optional system audio and microphone."
                .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::AudioError;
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
            "+frag_keyframe+empty_moov+default_base_moof",
            "-frag_duration",
            "1000000",
            "-flush_packets",
            "1",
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
    fn the_video_start_is_read_from_the_gdigrab_input() {
        let log = "Input #0, gdigrab, from 'desktop':\r\n  Duration: N/A, start: 1798113993.220401, bitrate: 1990 kb/s\r\nOutput #0, mp4\n";
        assert_eq!(parse_video_start(log), Some(1_798_113_993.220_401));
        assert_eq!(parse_video_start("Duration: N/A, start: 5.0,"), None);
        assert_eq!(
            parse_video_start("Input #0, gdigrab\n  Duration: N/A, start: 0.000000, bitrate"),
            None
        );
    }

    #[test]
    fn the_duration_is_read_from_ffmpeg_output() {
        let log = "  Duration: 01:02:03.45, start: 0.000000, bitrate: 1 kb/s";
        assert_eq!(parse_duration(log), Some(3723.45));
        assert_eq!(parse_duration("  Duration: N/A, start: 0"), None);
    }

    fn filter_of(args: &[OsString]) -> String {
        let at = args
            .iter()
            .position(|arg| arg == "-filter_complex")
            .unwrap();
        args[at + 1].to_string_lossy().into_owned()
    }

    #[test]
    fn one_source_is_trimmed_and_padded_to_the_video() {
        let args = mux_args(
            Some(Path::new("v.mp4")),
            &[PathBuf::from("s.pcm")],
            1.25,
            10.5,
            Path::new("out.mp4"),
        );
        assert_eq!(
            filter_of(&args),
            "[1:a]atrim=start=1.250000,asetpts=PTS-STARTPTS[a0];\
             [a0]apad=whole_dur=10.500000,atrim=duration=10.500000[a]"
        );
        let text: Vec<_> = args.iter().map(|arg| arg.to_string_lossy()).collect();
        let text = text.join(" ");
        assert!(text.contains("-f f32le -ar 48000 -ac 2 -i s.pcm"));
        assert!(text.contains("-map 0:v:0 -c:v copy -map [a] -c:a aac -b:a 192k"));
        assert_eq!(args.last().unwrap(), "out.mp4");
    }

    #[test]
    fn two_sources_are_mixed_without_normalising_and_limited() {
        let inputs = [PathBuf::from("s.pcm"), PathBuf::from("m.pcm")];
        let video = Some(Path::new("v.mp4"));
        let args = mux_args(video, &inputs, -0.2, 3.0, Path::new("o.mp4"));
        let filter = filter_of(&args);
        assert!(filter.contains("[2:a]adelay=delays=200:all=1[a1]"));
        assert!(filter.contains(
            "[a0][a1]amix=inputs=2:duration=longest:normalize=0,alimiter=limit=0.95:level=false,apad"
        ));
    }

    #[test]
    fn a_video_without_audio_is_only_copied() {
        let args = mux_args(Some(Path::new("v.mp4")), &[], 0.0, 3.0, Path::new("o.mp4"));
        let expected =
            "-y -nostdin -nostats -i v.mp4 -map 0:v:0 -c:v copy -movflags +faststart o.mp4";
        assert_eq!(
            args,
            expected.split(' ').map(OsString::from).collect::<Vec<_>>()
        );
    }

    #[test]
    fn sound_can_be_saved_without_a_video() {
        let inputs = [PathBuf::from("s.pcm")];
        let args = mux_args(None, &inputs, 0.0, 3.0, Path::new("o.m4a"));
        assert!(filter_of(&args).starts_with("[0:a]atrim=start=0.000000"));
        assert!(!args.iter().any(|arg| arg == "0:v:0" || arg == "copy"));
    }

    #[test]
    fn the_mux_time_limit_grows_with_the_recording() {
        assert_eq!(mux_timeout(0.0), Duration::from_secs(60));
        assert_eq!(mux_timeout(7200.0), Duration::from_secs(7260));
    }

    #[test]
    fn warnings_name_lost_and_silent_sources() {
        let report = |kind, peak, error| Report {
            kind,
            device: String::new(),
            path: PathBuf::new(),
            frames: 0,
            expected_frames: 0,
            packets: 0,
            gaps: 0,
            gap_frames: 0,
            corrected_frames: 0,
            peak,
            rms: 0.0,
            error,
        };
        assert!(audio_warnings(&[report(SourceKind::System, 0.5, None)]).is_empty());
        assert_eq!(
            audio_warnings(&[report(SourceKind::Microphone, 0.0, None)]),
            ["No sound was detected from the microphone."]
        );
        let lost = audio_warnings(&[report(
            SourceKind::System,
            0.5,
            Some(AudioError::DeviceLost),
        )]);
        assert_eq!(lost.len(), 1);
        assert!(lost[0].contains("disconnected"));
    }

    #[test]
    fn recording_reports_its_audio_sources() {
        let capability = recording_capability();
        assert!(capability.available);
        assert!(capability.message.contains("system audio and microphone"));
    }
}
