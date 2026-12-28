use std::{
    ffi::OsString,
    fs::File,
    io::Write,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Condvar, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use tauri::{AppHandle, Manager};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::HANDLE,
        Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, DMDO_DEFAULT, ENUM_CURRENT_SETTINGS},
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        UI::WindowsAndMessaging::{GetSystemMetrics, SM_CMONITORS},
    },
};

use crate::{
    audio::{self, Report, SourceKind},
    cache_dir,
    names::{self, Kind, Time},
    recordings_dir,
    settings::SettingsState,
    shell, timestamp,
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
/// How long ddagrab may take to deliver its first frame. It needs about 0.2 s, and by
/// itself would wait for ever.
const FIRST_FRAME_LIMIT: Duration = Duration::from_secs(3);
/// The pause between attempts to capture a desktop that is not available.
const RETRY_INTERVAL: Duration = Duration::from_secs(1);
/// A desktop that stays away this long ends the recording. An unanswered UAC prompt closes
/// itself after 2 minutes.
const LOST_LIMIT: Duration = Duration::from_secs(5 * 60);
/// Taken off the end of what was recorded before a lock, because Windows reports a lock a
/// moment after it happened.
const LOCK_MARGIN: Duration = Duration::from_secs(1);
/// How long a paused FFmpeg may take to end.
const PAUSE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long after unlocking recording stays paused, because the lock screen may still be
/// fading out when Windows reports the unlock.
const UNLOCK_SETTLE: Duration = Duration::from_millis(1500);
/// How long after unlocking the audio devices may take to come back.
const DEVICE_WAIT: Duration = Duration::from_secs(10);
/// How long a gdigrab that has exited waits for a lock to be reported.
const LOCK_GRACE: Duration = Duration::from_secs(2);
/// Time a notification needs to leave the screen.
const NOTICE_WAIT: Duration = Duration::from_millis(700);
const NOTHING_RECORDED: &str = "Nothing was recorded before the PC was locked.";
const SIZE_CHANGED: &str = "The screen size or rotation changed, so the recording ended early.";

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

/// What takes the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grabber {
    /// Desktop Duplication: a real 30 frames per second, of one display.
    Ddagrab,
    /// Slower, but records every display.
    Gdigrab,
}

/// One video file. A recording has several if the desktop was away for a while.
struct Part {
    video: PathBuf,
    /// The first frame, in seconds after the origin of the recording, if it is known yet.
    start: Option<f64>,
}

/// A ddagrab recording that is waiting for the desktop to come back.
struct Lost {
    since: Instant,
    /// When the last attempt to capture again began.
    tried: Instant,
}

/// What FFmpeg reports once ddagrab delivers frames.
#[derive(Debug, PartialEq)]
struct Ready {
    /// Wall-clock time of the first frame.
    start: f64,
    size: (u32, u32),
}

/// What was recorded from a start or an unlock to the next lock or the stop.
struct Segment {
    /// What FFmpeg writes: fragmented MP4, readable even if FFmpeg dies. Stopping turns
    /// them into the finished file, adding the audio if there is any.
    parts: Vec<Part>,
    audio: Option<audio::Session>,
    /// What the audio recorded, once it is stopped.
    reports: Vec<Report>,
    /// Time zero of the audio and of `Part::start`, on the monotonic clock and as wall time.
    origin: Instant,
    origin_unix: f64,
    spawned_unix: f64,
    /// Ended by a lock: nothing after this many seconds after the origin may be kept.
    end: Option<f64>,
    /// The picture was already lost then, so it stands still until `end`.
    held: bool,
}

struct ActiveRecording {
    /// The FFmpeg writing the last part or, while the desktop is lost, the one trying to
    /// write the next.
    child: Option<Child>,
    grabber: Grabber,
    /// Segments ended by a lock.
    done: Vec<Segment>,
    /// The segment being recorded; `None` while paused.
    current: Option<Segment>,
    lost: Option<Lost>,
    /// The size of the picture, which every part must have; zero while not known.
    size: (u32, u32),
    /// Why the recording has to end, if the capture could not go on.
    failure: Option<String>,
    path: PathBuf,
    log: PathBuf,
    cache: PathBuf,
    kinds: Vec<SourceKind>,
    pause_on_lock: bool,
    /// The time recorded before the current segment, and when that one began to count.
    recorded: Duration,
    active_since: Instant,
    /// When resuming was last tried.
    resume_tried: Option<Instant>,
    /// When an FFmpeg was first seen to have exited without a lost desktop.
    exited: Option<Instant>,
    /// What the user should hear about when the recording is saved.
    notes: Vec<String>,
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
/// The file the running recording is making, also while it starts and is saved.
static IN_PROGRESS: Mutex<Option<PathBuf>> = Mutex::new(None);

fn note_in_progress(path: Option<PathBuf>) {
    *IN_PROGRESS.lock().unwrap_or_else(PoisonError::into_inner) = path;
}

pub(crate) fn in_progress_path() -> Option<PathBuf> {
    IN_PROGRESS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

fn lock_state() -> MutexGuard<'static, RecordingState> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn set_state(state: RecordingState) {
    match &state {
        RecordingState::Active(recording) => recording.show(),
        RecordingState::Idle | RecordingState::Ended(_) => {
            note_in_progress(None);
            shell::set_recording(None);
        }
        RecordingState::Busy { .. } => {}
    }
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

/// The arguments after the input, the same for both ways of capturing.
fn capture_args(input: &[&str], output: &Path) -> Vec<OsString> {
    let options = [
        // yuv420p needs even dimensions.
        "-vf",
        "crop=trunc(iw/2)*2:trunc(ih/2)*2",
        "-c:v",
        "libx264",
        "-preset",
        "veryfast",
        // No B-frames: they are stored out of order, and cutting the end off before a lock
        // would then let a later picture through.
        "-bf",
        "0",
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
    // -nostats keeps the progress counter from growing the log file.
    let mut args: Vec<OsString> = ["-y", "-nostats"]
        .iter()
        .chain(input)
        .chain(&options)
        .map(OsString::from)
        .collect();
    args.push(output.into());
    args
}

/// Records every display with gdigrab.
fn recording_args(output: &Path) -> Vec<OsString> {
    let input = [
        "-f",
        "gdigrab",
        "-framerate",
        "30",
        "-draw_mouse",
        "1",
        "-i",
        "desktop",
    ];
    capture_args(&input, output)
}

/// Records the only display with ddagrab.
///
/// The clock: ddagrab stamps each frame with the time since its first one on a monotonic
/// clock, starting at zero. `setpts` adds the wall-clock time of the first frame once, so
/// that FFmpeg reports when that frame was taken, while the spacing of all the others stays
/// monotonic. The audio follows the performance counter, so a correction of the wall clock
/// during a long recording moves neither of them.
///
/// `setparams` removes the colour tags that only ddagrab would add to the file.
fn ddagrab_args(output: &Path) -> Vec<OsString> {
    let input = [
        "-f",
        "lavfi",
        "-i",
        "ddagrab=framerate=30:draw_mouse=1,\
         setpts='PTS+st(0,if(eq(N,0),RTCTIME/(TB*1000000)-PTS,ld(0)))',\
         hwdownload,format=bgra,\
         setparams=range=unknown:color_primaries=unknown:color_trc=unknown:colorspace=unknown",
    ];
    capture_args(&input, output)
}

/// ddagrab takes one display and does not turn its picture upright.
fn choose_grabber(displays: i32, rotated: bool) -> Grabber {
    if displays == 1 && !rotated {
        Grabber::Ddagrab
    } else {
        Grabber::Gdigrab
    }
}

/// The number of active displays, and whether the primary one is rotated.
fn displays() -> (i32, bool) {
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: a null name means the primary display, and `mode` says how large it is.
    let (count, known) = unsafe {
        (
            GetSystemMetrics(SM_CMONITORS),
            EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut mode).as_bool(),
        )
    };
    // SAFETY: for a display, this member of the union is the one that is filled in.
    let orientation = unsafe { mode.Anonymous1.Anonymous2.dmDisplayOrientation };
    (count, !known || orientation != DMDO_DEFAULT)
}

/// The wall-clock time of the first frame, which FFmpeg reports as the input start time.
fn parse_video_start(log: &str) -> Option<f64> {
    let at = log
        .find("Input #0, gdigrab")
        .or_else(|| log.find("Input #0, lavfi, from 'ddagrab"))?;
    let value = log[at..].split_once("start: ")?.1.split(',').next()?;
    let seconds: f64 = value.trim().parse().ok()?;
    // Anything this small is not a time since 1970.
    (seconds.is_finite() && seconds > 1e9).then_some(seconds)
}

/// The width and height of the first video stream that the log describes.
fn parse_video_size(log: &str) -> Option<(u32, u32)> {
    let line = log.split_once("Video: ")?.1.lines().next()?;
    line.split(", ").find_map(|field| {
        let (width, height) = field.split_whitespace().next()?.split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    })
}

/// `Some` once FFmpeg has a frame: it only describes its output after encoding one.
fn parse_ready(log: &str) -> Option<Ready> {
    if !log.contains("\nOutput #0") {
        return None;
    }
    Some(Ready {
        start: parse_video_start(log)?,
        size: parse_video_size(log)?,
    })
}

/// Desktop Duplication loses the desktop to a UAC prompt, the lock screen or a change of
/// display mode, and FFmpeg then ends, with a successful status.
fn desktop_lost(log: &str) -> bool {
    // Whichever of its calls ddagrab happens to be in when the desktop goes.
    [
        "AcquireNextFrame failed",
        "ReleaseFrame failed",
        "Failed getting pointer shape",
    ]
    .iter()
    .any(|sign| log.contains(sign))
}

/// Turns a wall-clock time of a moment ago into seconds after `origin`. The wall clock only
/// bridges that moment, so later corrections of it do not matter.
fn after_origin(origin: Instant, wall: f64) -> f64 {
    origin.elapsed().as_secs_f64() - (audio::unix_now() - wall)
}

/// The first part keeps the name a recording has always had while it is being made.
fn part_path(path: &Path, number: usize) -> PathBuf {
    if number == 1 {
        path.with_extension("video.mp4")
    } else {
        path.with_extension(format!("video-{number}.mp4"))
    }
}

const LIST_HEADER: &str = "ffconcat version 1.0\n";

fn list_file(part: &Part) -> String {
    let name = part.video.file_name().unwrap_or_default().to_string_lossy();
    format!("file '{name}'\n")
}

/// A segment as it goes into a recording that was paused or cut.
struct Stretch<'a> {
    /// The parts, each with a known start.
    parts: &'a [Part],
    /// Seconds of video in the last part.
    last: f64,
    end: Option<f64>,
    held: bool,
}

impl Stretch<'_> {
    fn first(&self) -> f64 {
        self.parts
            .first()
            .and_then(|part| part.start)
            .unwrap_or(0.0)
    }

    /// Seconds from the first frame that are kept. `followed` says that more comes after it,
    /// so that a held picture can stand until then.
    fn length(&self, followed: bool) -> f64 {
        let start = self.parts.last().and_then(|part| part.start).unwrap_or(0.0);
        let recorded = start - self.first() + self.last;
        match self.end.map(|end| (end - self.first()).max(0.0)) {
            Some(cut) if self.held && followed => cut,
            Some(cut) => cut.min(recorded),
            None => recorded,
        }
    }
}

/// The list of all parts of all stretches, without the pauses between them.
fn stretch_list(stretches: &[Stretch]) -> String {
    let mut list = String::from(LIST_HEADER);
    for (number, stretch) in stretches.iter().enumerate() {
        let length = stretch.length(number + 1 < stretches.len());
        let at = |part: &Part| part.start.unwrap_or(0.0) - stretch.first();
        let kept: Vec<&Part> = stretch
            .parts
            .iter()
            .filter(|part| at(part) < length)
            .collect();
        for (index, part) in kept.iter().enumerate() {
            list.push_str(&list_file(part));
            let next = kept.get(index + 1).map(|next| at(next));
            let span = next.unwrap_or(length) - at(part);
            if next.is_none() && stretch.end.is_some() {
                list.push_str(&format!("outpoint {span:.6}\n"));
            }
            list.push_str(&format!("duration {span:.6}\n"));
        }
    }
    list
}

/// An `ffconcat` file, which FFmpeg recognises by its first line. Each part lasts until the
/// next one starts, so the picture stands still while the desktop was away. The names are
/// relative to the list, which lies beside the parts.
fn join_list(parts: &[Part]) -> String {
    let mut list = String::from(LIST_HEADER);
    for (index, part) in parts.iter().enumerate() {
        list.push_str(&list_file(part));
        let next = parts.get(index + 1).and_then(|next| next.start);
        if let (Some(start), Some(next)) = (part.start, next) {
            list.push_str(&format!("duration {:.6}\n", next - start));
        }
    }
    list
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
        // A list of parts: their names may hold spaces, which FFmpeg otherwise refuses.
        if video
            .extension()
            .is_some_and(|extension| extension == "txt")
        {
            args.extend(["-safe", "0"].map(OsString::from));
        }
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

/// A job that ends its processes when its last handle is closed.
fn new_capture_job() -> windows::core::Result<OwnedHandle> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: without security attributes the handle is not inherited, so no other process
    // can keep the job open. The new handle is owned by nothing else, and `limits` is the
    // structure that this information class takes, with its size.
    unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null())?;
        let owned = OwnedHandle::from_raw_handle(job.0);
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )?;
        Ok(owned)
    }
}

/// Puts a capturing FFmpeg, and whatever it starts, into the job of this process. Windows
/// closes the job when the app ends, however it ends, so the screen is never recorded
/// without the app.
fn end_with_app(child: &Child) -> windows::core::Result<()> {
    // Never closed: that is left to Windows.
    static JOB: Mutex<Option<OwnedHandle>> = Mutex::new(None);
    let mut slot = JOB.lock().unwrap_or_else(PoisonError::into_inner);
    let job = match &mut *slot {
        Some(job) => job,
        empty => empty.insert(new_capture_job()?),
    };
    // SAFETY: both handles are open for the whole call.
    unsafe { AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle())) }
}

/// The only place where an FFmpeg that captures the screen is started.
fn spawn_capture(args: &[OsString], log: &Path) -> Result<Child, String> {
    let stderr =
        File::create(log).map_err(|error| format!("Could not create the FFmpeg log: {error}"))?;
    let mut child = ffmpeg()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .map_err(|error| format!("Could not start FFmpeg recording: {error}"))?;
    if let Err(error) = end_with_app(&child) {
        kill(&mut child);
        return Err(format!(
            "Could not start FFmpeg recording: FFmpeg could not be set to end with SnipRecord ({error})."
        ));
    }
    Ok(child)
}

/// Starts ddagrab and waits for its first frame. `None` means it cannot be used now, and
/// nothing of it is left.
fn start_ddagrab(video: &Path, log: &Path) -> Option<(Child, Ready)> {
    let mut child = spawn_capture(&ddagrab_args(video), log).ok()?;
    let started = Instant::now();
    loop {
        if let Some(ready) = parse_ready(&read_log(log)) {
            return Some((child, ready));
        }
        if !matches!(child.try_wait(), Ok(None)) || started.elapsed() >= FIRST_FRAME_LIMIT {
            kill(&mut child);
            let _ = std::fs::remove_file(video);
            return None;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn start_gdigrab(video: &Path, log: &Path) -> Result<Child, String> {
    let mut child = spawn_capture(&recording_args(video), log).inspect_err(|_| {
        let _ = std::fs::remove_file(video);
    })?;
    thread::sleep(START_CHECK);
    let failure = match child.try_wait() {
        Ok(None) => return Ok(child),
        Ok(Some(_)) => with_log("FFmpeg stopped immediately.", log),
        Err(error) => {
            kill(&mut child);
            format!("Could not check FFmpeg: {error}")
        }
    };
    let _ = std::fs::remove_file(video);
    Err(failure)
}

fn spawn_recording(
    app: &AppHandle,
    system_audio: bool,
    microphone: bool,
) -> Result<ActiveRecording, String> {
    check_ffmpeg()?;
    if shell::dismiss_notice() {
        thread::sleep(NOTICE_WAIT);
    }
    let cache = cache_dir(app)?;
    audio::remove_stale_files(&cache);
    let id = timestamp();
    let recordings = recordings_dir(app)?;
    let options = app.state::<SettingsState>().options();
    let stem = options.name_format.stem(Kind::Recording, Time::now(), &id);
    let path = names::unused_recording(&recordings, &stem);
    note_in_progress(Some(path.clone()));
    let log = cache.join("ffmpeg-recording.log");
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
    let mut segment = Segment::new(audio);
    let origin = segment.origin;
    // Never the final name: finishing writes `path` from this file and then removes it.
    let video = part_path(&path, 1);
    let (display_count, rotated) = displays();
    let duplicated = match choose_grabber(display_count, rotated) {
        Grabber::Ddagrab => start_ddagrab(&video, &log),
        Grabber::Gdigrab => None,
    };
    let (child, grabber, start, size) = match duplicated {
        Some((child, ready)) => {
            let start = after_origin(origin, ready.start);
            (child, Grabber::Ddagrab, Some(start), ready.size)
        }
        None => {
            // Again, because ddagrab may have been tried first.
            segment.spawned_unix = audio::unix_now();
            let child = start_gdigrab(&video, &log)?;
            let start = parse_video_start(&read_log(&log));
            let start = start.map(|wall| after_origin(origin, wall));
            (child, Grabber::Gdigrab, start, (0, 0))
        }
    };
    segment.parts.push(Part { video, start });
    Ok(ActiveRecording {
        child: Some(child),
        grabber,
        done: Vec::new(),
        current: Some(segment),
        lost: None,
        size,
        failure: None,
        path,
        log,
        cache,
        kinds,
        pause_on_lock: options.pause_on_lock,
        recorded: Duration::ZERO,
        active_since: Instant::now(),
        resume_tried: None,
        exited: None,
        notes: Vec::new(),
    })
}

impl Segment {
    fn new(audio: Option<audio::Session>) -> Self {
        let now = audio::unix_now();
        let origin_unix = audio.as_ref().map_or(now, |session| session.origin_unix);
        let since_origin = Duration::from_secs_f64((now - origin_unix).max(0.0));
        Self {
            parts: Vec::new(),
            audio,
            reports: Vec::new(),
            origin: Instant::now()
                .checked_sub(since_origin)
                .unwrap_or_else(Instant::now),
            origin_unix,
            spawned_unix: now,
            end: None,
            held: false,
        }
    }

    /// Gives the first part a start if FFmpeg's time was not read when it started.
    fn fill_start(&mut self, log: &str) {
        if let Some(first) = self.parts.first_mut() {
            if first.start.is_none() {
                let start =
                    parse_video_start(log).unwrap_or(self.spawned_unix + ASSUMED_VIDEO_DELAY);
                first.start = Some(start - self.origin_unix);
            }
        }
    }

    /// Closes the audio devices. The files stay until the segment is dropped.
    fn stop_audio(&mut self) {
        if let Some(session) = self.audio.as_mut() {
            self.reports.extend(session.stop());
        }
    }
}

impl ActiveRecording {
    /// Where the next part goes.
    fn next_part(&self) -> PathBuf {
        let made: usize = self
            .done
            .iter()
            .chain(&self.current)
            .map(|segment| segment.parts.len())
            .sum();
        part_path(&self.path, made + 1)
    }

    fn paused(&self) -> bool {
        self.current.is_none()
    }

    /// The time in the recording so far, without the pauses.
    fn seconds(&self) -> u64 {
        let current = self
            .current
            .as_ref()
            .filter(|segment| !segment.parts.is_empty())
            .map_or(Duration::ZERO, |_| self.active_since.elapsed());
        (self.recorded + current).as_secs()
    }

    /// Tells the tray icon.
    fn show(&self) {
        // Not the switch: after an unlock the microphone may not have opened again.
        let microphone = self
            .current
            .as_ref()
            .and_then(|segment| segment.audio.as_ref())
            .is_some_and(|audio| audio.has(SourceKind::Microphone));
        shell::set_recording(Some(shell::Indicator {
            microphone,
            paused: self.paused(),
        }));
    }

    /// Pauses if a lock has been reported. True if the PC is locked or was since the current
    /// segment began, also if the lock was over again before this was called.
    fn pause_if_locked(&mut self) -> bool {
        let Some(session) = shell::session().filter(|_| self.pause_on_lock) else {
            return false;
        };
        let during_segment = self
            .current
            .as_ref()
            .and_then(|segment| session.last_lock.filter(|&at| at > segment.origin));
        let Some(at) = during_segment.or(session.locked.then_some(session.since)) else {
            return false;
        };
        self.pause(at);
        true
    }

    /// The PC was locked at about `locked`: closes the audio devices and ends the picture.
    fn pause(&mut self, locked: Instant) {
        let Some(mut segment) = self.current.take() else {
            return;
        };
        // First, above all the microphone.
        segment.stop_audio();
        let lost = self.lost.take();
        if let Some(mut child) = self.child.take() {
            if lost.is_some() {
                kill(&mut child);
                let _ = std::fs::remove_file(self.next_part_after(&segment));
            } else {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(b"q\n");
                }
                if !matches!(wait_bounded(&mut child, PAUSE_TIMEOUT), Ok(Some(_))) {
                    kill(&mut child);
                }
            }
        }
        // Before the next FFmpeg writes over the log.
        let log = read_log(&self.log);
        if self.size == (0, 0) {
            self.size = parse_video_size(&log).unwrap_or_default();
        }
        segment.fill_start(&log);
        let cut = locked.checked_sub(LOCK_MARGIN).unwrap_or(segment.origin);
        segment.end = Some(cut.saturating_duration_since(segment.origin).as_secs_f64());
        segment.held = lost.is_some();
        self.exited = None;
        self.resume_tried = None;
        // A segment without a picture is forgotten, and its sound with it.
        if !segment.parts.is_empty() {
            self.recorded += cut.saturating_duration_since(self.active_since);
            self.done.push(segment);
        }
        self.show();
    }

    /// `next_part`, while `segment` is out of its place.
    fn next_part_after(&self, segment: &Segment) -> PathBuf {
        let made: usize = self.done.iter().map(|done| done.parts.len()).sum();
        part_path(&self.path, made + segment.parts.len() + 1)
    }

    /// The PC was unlocked at `unlocked`: opens the devices again and starts a new picture,
    /// which `tend` then waits for as after a lost desktop.
    fn resume(&mut self, unlocked: Instant) {
        if unlocked.elapsed() < UNLOCK_SETTLE
            || self
                .resume_tried
                .is_some_and(|tried| tried.elapsed() < RETRY_INTERVAL)
        {
            return;
        }
        self.resume_tried = Some(Instant::now());
        let id = timestamp();
        let audio = if self.kinds.is_empty() {
            None
        } else {
            match audio::Session::start(&self.kinds, &self.cache, &id) {
                Ok(session) => Some(session),
                // A device may need a moment after signing in.
                Err(_) if unlocked.elapsed() < DEVICE_WAIT => return,
                Err(_) => {
                    let (session, errors) =
                        audio::Session::start_available(&self.kinds, &self.cache, &id);
                    self.notes.extend(errors.into_iter().map(|error| {
                        format!("After the PC was unlocked, part of the sound is missing. {error}")
                    }));
                    Some(session)
                }
            }
        };
        self.current = Some(Segment::new(audio));
        let now = Instant::now();
        self.lost = Some(Lost {
            since: now,
            tried: now,
        });
        let video = self.next_part();
        self.child = spawn_capture(&self.grab_args(&video), &self.log).ok();
        self.show();
    }

    fn grab_args(&self, video: &Path) -> Vec<OsString> {
        match self.grabber {
            Grabber::Ddagrab => ddagrab_args(video),
            Grabber::Gdigrab => recording_args(video),
        }
    }
}

/// Looks after a running recording without ever blocking for long. True means that it is
/// over.
///
/// A recording whose desktop is lost goes on: the audio keeps running, and a new part is
/// started once the desktop can be captured again. While the PC is locked nothing runs.
fn tend(recording: &mut ActiveRecording) -> bool {
    let session = shell::session().filter(|_| recording.pause_on_lock);
    if recording.pause_if_locked() {
        return false;
    }
    if let Some(session) = session {
        if recording.paused() {
            recording.resume(session.since);
            return false;
        }
    }
    let exited = |child: &mut Child| !matches!(child.try_wait(), Ok(None));
    if recording.lost.is_none() {
        if !recording.child.as_mut().is_some_and(exited) {
            return false;
        }
        if recording.grabber == Grabber::Ddagrab && desktop_lost(&read_log(&recording.log)) {
            let now = Instant::now();
            recording.child = None;
            recording.lost = Some(Lost {
                since: now,
                tried: now,
            });
            return false;
        }
        // gdigrab may die of a lock before the lock is reported.
        if recording.grabber == Grabber::Gdigrab
            && session.is_some()
            && recording.exited.get_or_insert_with(Instant::now).elapsed() < LOCK_GRACE
        {
            return false;
        }
        if read_log(&recording.log).contains("Output parameters changed") {
            recording.failure = Some(SIZE_CHANGED.into());
        }
        return true;
    }
    let video = recording.next_part();
    let args = recording.grab_args(&video);
    let Some(lost) = &mut recording.lost else {
        return false;
    };
    let Some(child) = &mut recording.child else {
        if lost.since.elapsed() >= LOST_LIMIT {
            recording.failure = Some(
                "The screen could not be captured for 5 minutes, so the recording ended early."
                    .into(),
            );
            return true;
        }
        if lost.tried.elapsed() >= RETRY_INTERVAL {
            lost.tried = Instant::now();
            recording.child = spawn_capture(&args, &recording.log).ok();
        }
        return false;
    };
    // Checked first: what an FFmpeg that has exited wrote is complete.
    let gone = exited(child);
    match parse_ready(&read_log(&recording.log)) {
        Some(ready) => {
            // A turned display keeps its size here, and ddagrab would record it sideways.
            let turned = recording.grabber == Grabber::Ddagrab && displays().1;
            if (recording.size != (0, 0) && ready.size != recording.size) || turned {
                kill(child);
                recording.child = None;
                let _ = std::fs::remove_file(&video);
                recording.failure = Some(SIZE_CHANGED.into());
                return true;
            }
            if let Some(segment) = &mut recording.current {
                if segment.parts.is_empty() {
                    recording.active_since = Instant::now();
                }
                let start = Some(after_origin(segment.origin, ready.start));
                segment.parts.push(Part { video, start });
            }
            recording.lost = None;
        }
        None if gone || lost.tried.elapsed() >= FIRST_FRAME_LIMIT => {
            kill(child);
            recording.child = None;
            lost.tried = Instant::now();
            let _ = std::fs::remove_file(&video);
        }
        None => {}
    }
    false
}

/// Ask FFmpeg to finish the video, never waiting longer than `STOP_TIMEOUT`. An `Ok` with
/// `recording.lost` set means that the picture ends where the desktop was lost.
fn stop_video(recording: &mut ActiveRecording) -> Result<(), String> {
    if recording.failure.is_some() || recording.lost.is_some() {
        if let Some(mut child) = recording.child.take() {
            kill(&mut child);
            // It was only an attempt at a further part.
            let _ = std::fs::remove_file(recording.next_part());
        }
        return recording.failure.take().map_or(Ok(()), Err);
    }
    if recording.paused() {
        return Ok(());
    }
    let Some(mut child) = recording.child.take() else {
        return Err("FFmpeg stopped unexpectedly, so the recording ended early.".into());
    };
    if let Ok(Some(_)) = child.try_wait() {
        // The desktop may have been lost just before the watcher could see it.
        if recording.grabber == Grabber::Ddagrab && desktop_lost(&read_log(&recording.log)) {
            let now = Instant::now();
            recording.lost = Some(Lost {
                since: now,
                tried: now,
            });
            return Ok(());
        }
        return Err("FFmpeg stopped unexpectedly, so the recording ended early.".into());
    }
    // A failed write means FFmpeg has just exited; the status below reports that.
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"q\n");
    }
    let written = recording
        .current
        .as_ref()
        .and_then(|segment| segment.parts.last())
        .is_some_and(|part| part.video.is_file());
    match wait_bounded(&mut child, STOP_TIMEOUT) {
        Ok(Some(status)) if status.success() && written => Ok(()),
        Ok(Some(_)) => Err("FFmpeg failed, so the recording may be incomplete.".into()),
        Ok(None) => {
            kill(&mut child);
            Err("FFmpeg did not stop in time and was ended.".into())
        }
        Err(error) => {
            kill(&mut child);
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
fn examine(cache: &Path, video: &Path) -> (Option<f64>, String) {
    let log = cache.join("ffmpeg-mux.log");
    // Without an output, FFmpeg only describes the input, then exits with an error.
    let probe = [OsString::from("-hide_banner"), "-i".into(), video.into()];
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

/// Only a file that FFmpeg has positively found to be empty may be deleted.
fn is_empty_video(examined: &str) -> bool {
    ["moov atom not found", "Duration: N/A"]
        .iter()
        .any(|sign| examined.contains(sign))
}

/// Turns the video into the finished recording, with the audio if there is any. The video
/// is never lost: if this fails it is kept as it is, and a warning says why. `last` is the
/// length of the last part.
fn complete(
    recording: &ActiveRecording,
    segment: &Segment,
    stopped_unix: f64,
    last: Option<f64>,
    warnings: &mut Vec<String>,
) -> PathBuf {
    let mixed = recording.path.with_extension("mux.mp4");
    let list = recording.path.with_extension("parts.txt");
    let parts = &segment.parts;
    let reports = &segment.reports;
    let written = last
        .ok_or_else(|| "the length of the video could not be read.".to_string())
        .and_then(|last| {
            // Parts are only added with a known start; a single one does not need it here.
            let first = parts[0].start;
            let duration = last
                + parts[parts.len() - 1]
                    .start
                    .zip(first)
                    .map_or(0.0, |(end, start)| end - start);
            let mut offset = 0.0;
            if !reports.is_empty() {
                offset = first.unwrap_or_else(|| {
                    let start = parse_video_start(&read_log(&recording.log)).unwrap_or_else(|| {
                        warnings.push(
                            "The start time of the video was not reported, so sound may be out of sync."
                                .into(),
                        );
                        // The last frame was taken about when FFmpeg was told to stop.
                        (stopped_unix - duration)
                            .max(segment.spawned_unix + ASSUMED_VIDEO_DELAY)
                    });
                    start - segment.origin_unix
                });
            }
            let video = if parts.len() > 1 {
                std::fs::write(&list, join_list(parts))
                    .map_err(|error| format!("its parts could not be listed: {error}"))?;
                &list
            } else {
                &parts[0].video
            };
            let inputs: Vec<PathBuf> = reports.iter().map(|report| report.path.clone()).collect();
            let args = mux_args(Some(video), &inputs, offset, duration, &mixed);
            write_output(recording, &args, duration, &mixed)
        })
        .and_then(|()| {
            std::fs::rename(&mixed, &recording.path)
                .map_err(|error| format!("the finished file could not be renamed: {error}"))
        });
    let _ = std::fs::remove_file(&list);
    finished(recording, parts.iter(), reports, written, &mixed, warnings)
}

/// Removes the parts, or keeps them and says why there is no finished file.
fn finished<'a>(
    recording: &ActiveRecording,
    parts: impl Iterator<Item = &'a Part>,
    reports: &[Report],
    written: Result<(), String>,
    mixed: &Path,
    warnings: &mut Vec<String>,
) -> PathBuf {
    let parts: Vec<&Part> = parts.collect();
    match written {
        Ok(()) => {
            for part in parts {
                let _ = std::fs::remove_file(&part.video);
            }
            recording.path.clone()
        }
        Err(error) => {
            let _ = std::fs::remove_file(mixed);
            let sound = if reports.is_empty() {
                ""
            } else {
                "This recording has no sound. "
            };
            warnings.insert(0, format!("{sound}The video was saved, but {error}"));
            for part in &parts[1..] {
                warnings.push(format!(
                    "A later part of the video is in {}",
                    part.video.display()
                ));
            }
            keep_video(&parts[0].video, &recording.path)
        }
    }
}

/// Puts the sound of each source of all segments into one file, `lengths` seconds each.
/// `lead` is how far into the sound of a segment its stretch begins.
fn join_sound(
    recording: &ActiveRecording,
    segments: &[&Segment],
    leads: &[f64],
    lengths: &[f64],
) -> Result<Vec<PathBuf>, String> {
    let rate = f64::from(audio::SAMPLE_RATE);
    let id = format!("{}-joined", timestamp());
    let mut joined = Vec::new();
    for &kind in &recording.kinds {
        // Edges are rounded rather than lengths, so that errors do not add up.
        let mut at = 0.0;
        let pieces: Vec<audio::Piece> = segments
            .iter()
            .zip(leads.iter().zip(lengths))
            .map(|(segment, (lead, length))| {
                let from = (at * rate).round() as u64;
                at += length;
                audio::Piece {
                    file: segment
                        .reports
                        .iter()
                        .find(|report| report.kind == kind)
                        .map(|report| report.path.as_path()),
                    skip: (lead * rate).round() as i64,
                    frames: (at * rate).round() as u64 - from,
                }
            })
            .collect();
        let path = audio::pcm_path(&recording.cache, &id, kind);
        let result = audio::join(&pieces, &path);
        joined.push(path);
        if let Err(error) = result {
            remove_all(&joined);
            return Err(format!("the sound could not be joined: {error}"));
        }
    }
    Ok(joined)
}

fn remove_all(files: &[PathBuf]) {
    for file in files {
        let _ = std::fs::remove_file(file);
    }
}

/// `complete` for a recording that was paused or whose end has to be cut off. `last` is the
/// length of the last part of each segment.
fn complete_paused(
    recording: &ActiveRecording,
    segments: &[Segment],
    last: &[f64],
    warnings: &mut Vec<String>,
) -> Result<PathBuf, String> {
    let stretches: Vec<Stretch> = segments
        .iter()
        .zip(last)
        .map(|(segment, &last)| Stretch {
            parts: &segment.parts,
            last,
            end: segment.end,
            held: segment.held,
        })
        .collect();
    let lengths: Vec<f64> = stretches
        .iter()
        .enumerate()
        .map(|(number, stretch)| stretch.length(number + 1 < stretches.len()))
        .collect();
    let duration: f64 = lengths.iter().sum();
    if duration < 0.1 {
        // Only what came around the lock was recorded, and that is not to be kept.
        for part in segments.iter().flat_map(|segment| &segment.parts) {
            let _ = std::fs::remove_file(&part.video);
        }
        return Err(NOTHING_RECORDED.into());
    }
    // Joining the sound of hours takes a while.
    extend_busy(mux_timeout(duration) + BUSY_WAIT);
    let mixed = recording.path.with_extension("mux.mp4");
    let list = recording.path.with_extension("parts.txt");
    let leads: Vec<f64> = stretches.iter().map(Stretch::first).collect();
    let all: Vec<&Segment> = segments.iter().collect();
    let written = join_sound(recording, &all, &leads, &lengths).and_then(|sound| {
        let result = std::fs::write(&list, stretch_list(&stretches))
            .map_err(|error| format!("its parts could not be listed: {error}"))
            .and_then(|()| {
                let args = mux_args(Some(&list), &sound, 0.0, duration, &mixed);
                write_output(recording, &args, duration, &mixed)
            });
        remove_all(&sound);
        result
    });
    let written = written.and_then(|()| {
        std::fs::rename(&mixed, &recording.path)
            .map_err(|error| format!("the finished file could not be renamed: {error}"))
    });
    let _ = std::fs::remove_file(&list);
    let reports: Vec<Report> = segments.iter().flat_map(|s| s.reports.clone()).collect();
    let parts = segments.iter().flat_map(|segment| &segment.parts);
    Ok(finished(
        recording, parts, &reports, written, &mixed, warnings,
    ))
}

/// For a video that cannot be used: keeps the sound on its own.
fn save_sound(recording: &ActiveRecording, segments: &[Segment]) -> Option<PathBuf> {
    let rate = f64::from(audio::SAMPLE_RATE);
    let lengths: Vec<f64> = segments
        .iter()
        .map(|segment| {
            let frames = segment.reports.iter().map(|report| report.frames).max();
            frames.unwrap_or(0) as f64 / rate
        })
        .collect();
    let duration: f64 = lengths.iter().sum();
    if duration <= 0.0 {
        return None;
    }
    let all: Vec<&Segment> = segments.iter().collect();
    let inputs = join_sound(recording, &all, &vec![0.0; all.len()], &lengths).ok()?;
    let output = recording.path.with_extension("m4a");
    let args = mux_args(None, &inputs, 0.0, duration, &output);
    let result = write_output(recording, &args, duration, &output);
    remove_all(&inputs);
    if result.is_ok() {
        Some(output)
    } else {
        let _ = std::fs::remove_file(&output);
        None
    }
}

/// One report for each source, for the warnings.
fn merged_reports(segments: &[Segment]) -> Vec<Report> {
    let mut merged: Vec<Report> = Vec::new();
    for report in segments.iter().flat_map(|segment| &segment.reports) {
        match merged.iter_mut().find(|other| other.kind == report.kind) {
            Some(other) => {
                other.peak = other.peak.max(report.peak);
                if other.error.is_none() {
                    other.error.clone_from(&report.error);
                }
            }
            None => merged.push(report.clone()),
        }
    }
    merged
}

/// The length of the last part of a segment, after dropping further parts that hold
/// nothing, and what FFmpeg said about it.
fn examine_segment(
    cache: &Path,
    segment: &mut Segment,
    unreadable: &mut Vec<String>,
) -> (Option<f64>, String) {
    loop {
        let video = &segment.parts[segment.parts.len() - 1].video;
        let (duration, examined) = examine(cache, video);
        if duration.is_some() || segment.parts.len() == 1 {
            return (duration, examined);
        }
        // A further part that holds nothing must not cost the ones before it.
        if !(is_empty_video(&examined) && std::fs::remove_file(video).is_ok()) {
            unreadable.push(format!("{} could not be read.", video.display()));
        }
        segment.parts.pop();
    }
}

fn finalize(mut recording: ActiveRecording) -> Result<RecordingResult, String> {
    // A lock that the watcher has not acted on yet.
    recording.pause_if_locked();
    let stopped_unix = audio::unix_now();
    // Where an attempt at a further part would have written.
    let attempt = recording.next_part();
    let stopped = stop_video(&mut recording);
    // The sessions are kept until the end: dropping them deletes the PCM files.
    let mut segments = std::mem::take(&mut recording.done);
    let mut lost = false;
    if let Some(mut segment) = recording.current.take() {
        segment.stop_audio();
        // Without a picture it was still waiting for one after an unlock.
        if !segment.parts.is_empty() {
            lost = recording.lost.is_some();
            // Joining needs a start for every first part.
            if !segments.is_empty() {
                segment.fill_start(&read_log(&recording.log));
            }
            segments.push(segment);
        }
    }
    let mut unreadable = Vec::new();
    let mut lengths = Vec::new();
    let mut examined = String::new();
    let mut index = 0;
    while index < segments.len() {
        let (duration, text) =
            examine_segment(&recording.cache, &mut segments[index], &mut unreadable);
        examined = text;
        if duration.is_none() && segments.len() > 1 {
            let video = &segments[index].parts[0].video;
            if !(is_empty_video(&examined) && std::fs::remove_file(video).is_ok()) {
                unreadable.push(format!("{} could not be read.", video.display()));
            }
            segments.remove(index);
            continue;
        }
        lengths.push(duration);
        index += 1;
    }
    // Again, and only now: an ended FFmpeg can hold its file for a moment, for example if
    // `ffmpeg` on PATH is a shim that starts the real one.
    let _ = std::fs::remove_file(attempt);
    if segments.is_empty() {
        return Err(stopped.err().unwrap_or_else(|| NOTHING_RECORDED.into()));
    }
    let usable = lengths.iter().any(Option::is_some);
    if let (Err(error), false) = (&stopped, usable) {
        let video = &segments[0].parts[0].video;
        let mut message = format!("{error}\nThe video was not saved: ");
        if is_empty_video(&examined) && std::fs::remove_file(video).is_ok() {
            message.push_str("nothing playable had been written.");
        } else {
            message.push_str(&format!("{} could not be read.", video.display()));
        }
        if let Some(sound) = save_sound(&recording, &segments) {
            message.push_str(&format!("\nThe sound was saved to {}", sound.display()));
        }
        return Err(with_log(&message, &recording.log));
    }
    let mut warnings = audio_warnings(&merged_reports(&segments));
    warnings.append(&mut recording.notes);
    warnings.append(&mut unreadable);
    if stopped.is_ok() && lost {
        warnings.push(
            "The screen was not available when the recording stopped, so it ends where the picture was lost."
                .into(),
        );
    }
    let whole = segments.len() == 1 && (segments[0].end.is_none() || lengths[0].is_none());
    let path = if whole {
        complete(
            &recording,
            &segments[0],
            stopped_unix,
            lengths[0],
            &mut warnings,
        )
    } else {
        // A segment whose length is unknown can only be the only one.
        let lengths: Vec<f64> = lengths.iter().map(|length| length.unwrap_or(0.0)).collect();
        complete_paused(&recording, &segments, &lengths, &mut warnings)?
    };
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

/// Looks after the recording writing `path`, and finalizes it if it ends by itself.
fn watch(path: PathBuf) {
    loop {
        thread::sleep(WATCH_INTERVAL);
        let mut state = lock_state();
        match &mut *state {
            RecordingState::Active(recording) if recording.path == path => {
                if !tend(recording) {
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

/// Said once if the recording cannot pause although it should.
fn lock_warning(pause_on_lock: bool) -> Vec<String> {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !pause_on_lock || shell::session().is_some() || SAID.swap(true, Ordering::SeqCst) {
        return Vec::new();
    }
    vec![
        "Windows does not tell SnipRecord whether the PC is locked, so recordings do not pause \
         when you lock it."
            .into(),
    ]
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
            let warnings = lock_warning(recording.pause_on_lock);
            let watched = recording.path.clone();
            let path = watched.to_string_lossy().to_string();
            set_state(RecordingState::Active(Box::new(recording)));
            thread::spawn(move || watch(watched));
            Ok(RecordingResult { path, warnings })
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

/// Called while the app exits or Windows ends the session, so that the MP4 is not left
/// unfinished. A second caller waits until the first has saved it.
pub(crate) fn finalize_on_exit() {
    // Another thread may be saving; the time it needs depends on the recording.
    let mut state = wait_while_busy(lock_state(), |_| true);
    let previous = std::mem::replace(&mut *state, busy(false));
    drop(state);
    // A recording that ended by itself may not have been collected by the UI yet.
    let outcome = match previous {
        RecordingState::Active(recording) => Some(finalize(*recording)),
        RecordingState::Ended(outcome) => Some(outcome),
        _ => None,
    };
    set_state(RecordingState::Idle);
    match outcome {
        Some(Ok(result)) => result
            .warnings
            .iter()
            .for_each(|warning| eprintln!("{warning}")),
        Some(Err(error)) => eprintln!("{error}"),
        None => {}
    }
}

/// Whether a recording is being started or saved.
pub(crate) fn busy_now() -> bool {
    matches!(*lock_state(), RecordingState::Busy { .. })
}

#[derive(Debug, Serialize)]
pub struct RecordingStatus {
    running: bool,
    paused: bool,
    /// The length so far, without the pauses.
    seconds: u64,
}

#[tauri::command(async)]
pub fn recording_status() -> RecordingStatus {
    match &*lock_state() {
        RecordingState::Active(recording) => RecordingStatus {
            running: true,
            paused: recording.paused(),
            seconds: recording.seconds(),
        },
        _ => RecordingStatus {
            running: false,
            paused: false,
            seconds: 0,
        },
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
            "-bf",
            "0",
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

    #[test]
    fn ddagrab_is_only_for_one_upright_display() {
        assert_eq!(choose_grabber(1, false), Grabber::Ddagrab);
        assert_eq!(choose_grabber(1, true), Grabber::Gdigrab);
        assert_eq!(choose_grabber(2, false), Grabber::Gdigrab);
        assert_eq!(choose_grabber(0, false), Grabber::Gdigrab);
    }

    #[test]
    fn ddagrab_arguments_differ_from_gdigrab_only_in_the_input() {
        let dda = ddagrab_args(Path::new("out.mp4"));
        let gdi = recording_args(Path::new("out.mp4"));
        assert_eq!(dda[..2], gdi[..2]);
        assert_eq!(dda[2..5], ["-f", "lavfi", "-i"].map(OsString::from));
        let graph = dda[5].to_string_lossy();
        assert!(graph.starts_with("ddagrab=framerate=30:draw_mouse=1,setpts='PTS+st(0,"));
        assert!(graph.contains("RTCTIME"));
        assert!(graph.contains(",hwdownload,format=bgra,setparams=range=unknown:"));
        let after_input = gdi.iter().position(|arg| arg == "-vf").unwrap();
        assert_eq!(dda[6..], gdi[after_input..]);
    }

    const DDAGRAB_LOG: &str = "Input #0, lavfi, from 'ddagrab=framerate=30,hwdownload':\r\n  \
        Duration: N/A, start: 1798181626.554530, bitrate: N/A\r\n  \
        Stream #0:0: Video: wrapped_avframe, bgra(pc, gbr, progressive), 1280x1024 [SAR 1:1], 30 fps\r\n\
        Output #0, mp4, to 'out.mp4':\r\n";

    #[test]
    fn a_ddagrab_input_reports_its_start_and_size_once_it_has_a_frame() {
        assert_eq!(parse_video_start(DDAGRAB_LOG), Some(1_798_181_626.554_53));
        let ready = Ready {
            start: 1_798_181_626.554_53,
            size: (1280, 1024),
        };
        assert_eq!(parse_ready(DDAGRAB_LOG), Some(ready));
        let without_output = DDAGRAB_LOG.split("Output").next().unwrap();
        assert_eq!(parse_ready(without_output), None);
        // Without the wall-clock filter the start is not a time.
        let relative = DDAGRAB_LOG.replace("1798181626.554530", "0.000000");
        assert_eq!(parse_ready(&relative), None);
        let other = DDAGRAB_LOG.replace("'ddagrab", "'testsrc");
        assert_eq!(parse_video_start(&other), None);
    }

    #[test]
    fn only_a_lost_desktop_counts_as_an_interruption() {
        assert!(desktop_lost(
            "[ddagrab] DDA ReleaseFrame failed!
"
        ));
        assert!(desktop_lost(
            "[ddagrab] AcquireNextFrame failed: 887a0026\n"
        ));
        assert!(!desktop_lost("Output parameters changed!\n"));
        assert!(!desktop_lost(""));
    }

    #[test]
    fn a_wall_clock_time_is_placed_after_the_origin() {
        let origin = Instant::now() - Duration::from_secs(10);
        let placed = after_origin(origin, audio::unix_now() - 2.0);
        assert!((placed - 8.0).abs() < 0.5, "{placed}");
    }

    fn part(number: usize, start: f64) -> Part {
        Part {
            video: part_path(Path::new("C:/v/SnipRecord 2026-12-25 21.04.33.mp4"), number),
            start: Some(start),
        }
    }

    #[test]
    fn pauses_are_left_out_and_what_came_after_a_lock_is_cut() {
        let first = [part(1, 0.5)];
        let second = [part(2, 0.25), part(3, 4.25)];
        let stretches = [
            // Locked: 10 s of video, of which everything after 8.5 s goes.
            Stretch {
                parts: &first,
                last: 10.0,
                end: Some(8.5),
                held: false,
            },
            Stretch {
                parts: &second,
                last: 3.0,
                end: None,
                held: false,
            },
        ];
        assert_eq!(stretches[0].length(true), 8.0);
        assert_eq!(stretches[1].length(false), 7.0);
        assert_eq!(
            stretch_list(&stretches),
            "ffconcat version 1.0\n\
             file 'SnipRecord 2026-12-25 21.04.33.video.mp4'\n\
             outpoint 8.000000\nduration 8.000000\n\
             file 'SnipRecord 2026-12-25 21.04.33.video-2.mp4'\nduration 4.000000\n\
             file 'SnipRecord 2026-12-25 21.04.33.video-3.mp4'\nduration 3.000000\n"
        );
    }

    #[test]
    fn a_picture_lost_before_the_lock_stands_until_the_lock_if_more_follows() {
        let parts = [part(1, 1.0)];
        let stretch = Stretch {
            parts: &parts,
            last: 2.0,
            end: Some(9.0),
            held: true,
        };
        assert_eq!(stretch.length(true), 8.0);
        assert_eq!(stretch.length(false), 2.0);
        // Locked before the first frame could be kept.
        let early = Stretch {
            end: Some(0.5),
            held: false,
            ..stretch
        };
        assert_eq!(early.length(true), 0.0);
        assert!(!stretch_list(&[early]).contains("file"));
    }

    #[test]
    fn a_list_of_parts_is_read_even_with_spaces_in_their_names() {
        let list = Path::new("a b.parts.txt");
        let args = mux_args(Some(list), &[], 0.0, 1.0, Path::new("o.mp4"));
        assert_eq!(
            args[3..7],
            ["-safe", "0", "-i", "a b.parts.txt"].map(OsString::from)
        );
    }

    #[test]
    fn joined_parts_each_last_until_the_next_one_starts() {
        let path = Path::new("C:/it's here/recording-7.mp4");
        let part = |number, start| Part {
            video: part_path(path, number),
            start: Some(start),
        };
        assert_eq!(
            join_list(&[part(1, 0.25), part(2, 12.5), part(3, 20.0)]),
            "ffconcat version 1.0\n\
             file 'recording-7.video.mp4'\nduration 12.250000\n\
             file 'recording-7.video-2.mp4'\nduration 7.500000\n\
             file 'recording-7.video-3.mp4'\n"
        );
    }
}
