//! System audio (WASAPI loopback) and microphone capture into headerless PCM files.
//!
//! Every file is 48 kHz stereo f32le, and frame 0 is the same instant for all sources: the
//! origin of the session. Silence is inserted wherever a device delivered nothing, so a
//! position in the file is always the time elapsed since the origin.

use std::{
    fs::{File, OpenOptions},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicI64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use wasapi::{
    AudioCaptureClient, AudioClient, DeviceEnumerator, Direction, SampleType, StreamMode,
    WasapiError, WaveFormat,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
const BYTES_PER_FRAME: usize = CHANNELS * 4;

/// A timestamp this far from the file position is a real gap or overlap (20 ms).
const GAP_FRAMES: i64 = 960;
/// Drift correction starts at this error (10 ms) and stops at `RELEASE_FRAMES` (2 ms), so that
/// the file is left alone most of the time.
const ENGAGE_FRAMES: i64 = 480;
const RELEASE_FRAMES: i64 = 96;
/// While correcting, one frame is added or removed per this many frames (0.2 %).
const CORRECTION_INTERVAL: u64 = 480;
/// Silence is written this far behind the clock while no packets arrive (500 ms).
const IDLE_LAG_FRAMES: i64 = 24_000;
/// A peak below this (-90 dBFS) counts as no sound at all.
const SILENCE_PEAK: f32 = 3.2e-5;
/// WASAPI buffer, long enough to survive a stalled disk (1 s in 100 ns units).
const BUFFER_HNS: i64 = 10_000_000;
const POLL: Duration = Duration::from_millis(10);
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
const PCM_PREFIX: &str = "audio-";

/// What to do with one packet: write `silence`, then the packet without its first `skip`
/// frames, lengthened (positive) or shortened (negative) by `adjust` frames.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Placement {
    pub silence: u64,
    pub skip: u64,
    pub adjust: i64,
}

/// Keeps the file position of one source in step with the clock.
#[derive(Debug, Default)]
pub struct Timeline {
    pub written: u64,
    pub gaps: u64,
    pub gap_frames: u64,
    pub corrected_frames: u64,
    /// Cleared until a timestamp has been matched exactly, and again after silence was
    /// written without a packet.
    aligned: bool,
    idling: bool,
    /// -1, 0 or 1: the direction of the drift correction in progress.
    correcting: i64,
    since_correction: u64,
    /// Frames dropped as overlap without a normal packet in between.
    dropped_run: u64,
}

impl Timeline {
    /// `at` is the packet's time in frames since the origin, or `None` if it is unusable.
    pub fn place(&mut self, at: Option<i64>, frames: u64, discontinuity: bool) -> Placement {
        let mut placement = Placement::default();
        let was_idle = std::mem::take(&mut self.idling);
        if let Some(at) = at {
            let error = at - self.written as i64;
            let exact = !self.aligned || discontinuity;
            self.aligned = true;
            if error > GAP_FRAMES || (exact && error > 0) {
                placement.silence = error as u64;
                // Silence that continues an idle run belongs to the gap already counted.
                if !was_idle {
                    self.gaps += 1;
                }
                self.gap_frames += placement.silence;
                self.correcting = 0;
            } else if error < -GAP_FRAMES || (exact && error < 0) {
                // More than a second of overlap means the timestamps are wrong, not that
                // the audio was already written.
                if self.dropped_run < u64::from(SAMPLE_RATE) {
                    placement.skip = error.unsigned_abs().min(frames);
                    self.dropped_run += placement.skip;
                }
                self.correcting = 0;
            } else {
                self.dropped_run = 0;
                placement.adjust = self.correction(error, frames);
            }
        }
        self.written += placement.silence + frames - placement.skip;
        self.written = self.written.saturating_add_signed(placement.adjust);
        placement
    }

    fn correction(&mut self, error: i64, frames: u64) -> i64 {
        if self.correcting == 0 && error.abs() > ENGAGE_FRAMES {
            self.correcting = error.signum();
            self.since_correction = 0;
        } else if error * self.correcting <= RELEASE_FRAMES {
            self.correcting = 0;
        }
        if self.correcting == 0 {
            return 0;
        }
        self.since_correction += frames;
        let count = self.since_correction / CORRECTION_INTERVAL;
        self.since_correction %= CORRECTION_INTERVAL;
        self.corrected_frames += count;
        count as i64 * self.correcting
    }

    /// Silence to write because nothing has arrived, given the current time.
    pub fn idle(&mut self, now: i64) -> u64 {
        let behind = now - IDLE_LAG_FRAMES - self.written as i64;
        if behind <= 0 {
            return 0;
        }
        if !self.idling {
            self.gaps += 1;
            self.idling = true;
        }
        self.aligned = false;
        self.correcting = 0;
        self.written += behind as u64;
        self.gap_frames += behind as u64;
        behind as u64
    }

    /// Ends the timeline at `stop` and returns the silence still missing. A file that already
    /// reaches past `stop` has to be cut to `written` frames.
    pub fn finish(&mut self, stop: u64) -> u64 {
        let missing = stop.saturating_sub(self.written);
        if missing > u64::from(SAMPLE_RATE) / 2 && !self.idling {
            self.gaps += 1;
        }
        self.gap_frames += missing;
        self.written = stop;
        missing
    }
}

/// Spreads `adjust` added or removed stereo frames evenly over the samples.
fn stretch(samples: &[f32], adjust: i64) -> Vec<f32> {
    let frames = samples.len() / CHANNELS;
    let target = frames.saturating_add_signed(adjust as isize);
    (0..target)
        .flat_map(|index| {
            let source = index * frames / target;
            samples[source * CHANNELS..(source + 1) * CHANNELS]
                .iter()
                .copied()
        })
        .collect()
}

fn frames_from_hns(hns: i64) -> i64 {
    (i128::from(hns) * i128::from(SAMPLE_RATE) / 10_000_000) as i64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    System,
    Microphone,
}

impl SourceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "system audio",
            Self::Microphone => "microphone",
        }
    }

    fn file_name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Microphone => "mic",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioError {
    NoDevice,
    AccessDenied,
    DeviceLost,
    Other(String),
}

impl AudioError {
    pub fn message(&self, kind: SourceKind) -> String {
        let (device, label) = match kind {
            SourceKind::System => ("playback device", kind.label()),
            SourceKind::Microphone => ("microphone", kind.label()),
        };
        match self {
            Self::NoDevice => {
                format!("No {device} was found. Connect one, or turn the {label} switch off.")
            }
            Self::AccessDenied if kind == SourceKind::Microphone => {
                "Windows denied access to the microphone. Turn on Settings > Privacy & security \
                 > Microphone > Let desktop apps access your microphone."
                    .into()
            }
            Self::AccessDenied => format!("Windows denied access to the {device}."),
            Self::DeviceLost => {
                format!("The {device} was disconnected or changed, so {label} stopped.")
            }
            Self::Other(detail) => format!("Could not record {label}: {detail}"),
        }
    }
}

/// Sorts a Windows error code into the kinds a user can act on.
fn classify(hresult: i32, detail: &str) -> AudioError {
    match hresult as u32 {
        // ERROR_NOT_FOUND: there is no default endpoint.
        0x8007_0490 => AudioError::NoDevice,
        0x8007_0005 => AudioError::AccessDenied,
        // Device invalidated, audio service stopped, resources invalidated.
        0x8889_0004 | 0x8889_0010 | 0x8889_0026 => AudioError::DeviceLost,
        _ => AudioError::Other(detail.to_string()),
    }
}

fn audio_error(error: WasapiError) -> AudioError {
    match &error {
        WasapiError::Windows(inner) => classify(inner.code().0, &error.to_string()),
        _ => AudioError::Other(error.to_string()),
    }
}

fn io_error(error: io::Error) -> AudioError {
    AudioError::Other(format!("could not write the temporary audio file: {error}"))
}

/// The performance counter in 100 ns units, the clock of the WASAPI packet timestamps.
fn now_hns() -> i64 {
    let (mut counter, mut frequency) = (0, 0);
    // SAFETY: both calls only write to the integer passed in, and cannot fail on Windows 10.
    unsafe {
        let _ = QueryPerformanceCounter(&mut counter);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    (i128::from(counter) * 10_000_000 / i128::from(frequency.max(1))) as i64
}

/// Seconds since 1970 on the wall clock, the clock FFmpeg reports for the video.
pub fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// What one source recorded.
#[derive(Debug, Clone)]
pub struct Report {
    pub kind: SourceKind,
    pub device: String,
    pub path: PathBuf,
    pub frames: u64,
    pub expected_frames: u64,
    pub packets: u64,
    pub gaps: u64,
    pub gap_frames: u64,
    pub corrected_frames: u64,
    pub peak: f32,
    pub rms: f64,
    pub error: Option<AudioError>,
}

impl Report {
    pub fn is_silent(&self) -> bool {
        self.peak < SILENCE_PEAK
    }

    fn empty(kind: SourceKind, device: String, path: PathBuf) -> Self {
        Self {
            kind,
            device,
            path,
            frames: 0,
            expected_frames: 0,
            packets: 0,
            gaps: 0,
            gap_frames: 0,
            corrected_frames: 0,
            peak: 0.0,
            rms: 0.0,
            error: None,
        }
    }
}

/// An open and started stream. It only lives on its own thread.
struct Stream {
    client: AudioClient,
    capture: AudioCaptureClient,
    device: String,
}

fn open(kind: SourceKind) -> Result<Stream, AudioError> {
    // Loopback is a capture stream on a playback device.
    let endpoint = match kind {
        SourceKind::System => Direction::Render,
        SourceKind::Microphone => Direction::Capture,
    };
    let device = DeviceEnumerator::new()
        .and_then(|devices| devices.get_default_device(endpoint))
        .map_err(audio_error)?;
    let name = device
        .get_friendlyname()
        .unwrap_or_else(|_| "Unknown device".into());
    let mut client = device.get_iaudioclient().map_err(audio_error)?;
    let format = WaveFormat::new(
        32,
        32,
        SampleType::Float,
        SAMPLE_RATE as usize,
        CHANNELS,
        None,
    );
    let mode = StreamMode::PollingShared {
        autoconvert: true,
        buffer_duration_hns: BUFFER_HNS,
    };
    client
        .initialize_client(&format, Direction::Capture, mode, None)
        .map_err(audio_error)?;
    let capture = client.get_audiocaptureclient().map_err(audio_error)?;
    client.start_stream().map_err(audio_error)?;
    Ok(Stream {
        client,
        capture,
        device: name,
    })
}

/// The PCM file of one source, with its level statistics.
struct Sink {
    file: BufWriter<File>,
    line: Timeline,
    peak: f32,
    square_sum: f64,
}

impl Sink {
    fn create(path: &Path) -> io::Result<Self> {
        // Without delete sharing, another instance cannot remove a file that is in use.
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(0x1 | 0x2)
            .open(path)?;
        Ok(Self {
            file: BufWriter::new(file),
            line: Timeline::default(),
            peak: 0.0,
            square_sum: 0.0,
        })
    }

    fn silence(&mut self, frames: u64) -> io::Result<()> {
        let zeros = [0u8; 4096];
        let mut left = frames * BYTES_PER_FRAME as u64;
        while left > 0 {
            let count = left.min(zeros.len() as u64) as usize;
            self.file.write_all(&zeros[..count])?;
            left -= count as u64;
        }
        Ok(())
    }

    fn packet(&mut self, at: Option<i64>, samples: &[f32], discontinuity: bool) -> io::Result<()> {
        let frames = (samples.len() / CHANNELS) as u64;
        let placement = self.line.place(at, frames, discontinuity);
        self.silence(placement.silence)?;
        let kept = stretch(
            &samples[placement.skip as usize * CHANNELS..],
            placement.adjust,
        );
        for sample in kept {
            let sample = if sample.is_finite() { sample } else { 0.0 };
            self.peak = self.peak.max(sample.abs());
            self.square_sum += f64::from(sample) * f64::from(sample);
            self.file.write_all(&sample.to_le_bytes())?;
        }
        Ok(())
    }

    fn finish(&mut self, stop: u64) -> io::Result<()> {
        let missing = self.line.finish(stop);
        self.silence(missing)?;
        self.file.flush()?;
        self.file
            .get_ref()
            .set_len(self.line.written * BYTES_PER_FRAME as u64)
    }
}

/// Reads every waiting packet into the file.
fn drain(
    stream: &Stream,
    sink: &mut Sink,
    buffer: &mut [u8],
    origin_hns: i64,
    packets: &mut u64,
) -> Result<(), AudioError> {
    while stream
        .capture
        .get_next_packet_size()
        .map_err(audio_error)?
        .is_some_and(|frames| frames > 0)
    {
        // Packets flagged as silent arrive here as zeros.
        let (frames, info) = stream
            .capture
            .read_from_device(buffer)
            .map_err(audio_error)?;
        if frames == 0 {
            break;
        }
        *packets += 1;
        let samples: Vec<f32> = buffer[..frames as usize * BYTES_PER_FRAME]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect();
        let at = frames_from_hns(info.timestamp as i64 - origin_hns);
        // A time far in the future would fill the disk with silence.
        let latest = frames_from_hns(now_hns() - origin_hns) + i64::from(SAMPLE_RATE);
        let usable = !info.flags.timestamp_error && at <= latest;
        sink.packet(
            usable.then_some(at),
            &samples,
            info.flags.data_discontinuity,
        )
        .map_err(io_error)?;
    }
    Ok(())
}

/// Records until `stop_hns` is set, then ends the file exactly at that time.
fn record(
    stream: &Stream,
    sink: &mut Sink,
    origin_hns: i64,
    stop_hns: &AtomicI64,
    report: &mut Report,
) {
    let frames = stream
        .client
        .get_buffer_size()
        .map_or(SAMPLE_RATE * 2, |frames| frames.max(SAMPLE_RATE));
    let mut buffer = vec![0u8; frames as usize * BYTES_PER_FRAME];
    let mut lost = false;
    loop {
        // Read before draining, so that packets up to the stop time are included.
        let stop = stop_hns.load(Ordering::SeqCst);
        let mut result = if lost {
            Ok(())
        } else {
            drain(stream, sink, &mut buffer, origin_hns, &mut report.packets)
        };
        if let Err(error) = result {
            // The recording goes on; this source is silent from here.
            lost = true;
            report.error = Some(error);
        }
        let now = if stop == 0 { now_hns() } else { stop };
        let now = frames_from_hns(now - origin_hns);
        if stop != 0 {
            report.expected_frames = now.max(0) as u64;
            result = sink.finish(report.expected_frames).map_err(io_error);
        } else {
            let missing = sink.line.idle(now);
            result = sink.silence(missing).map_err(io_error);
        }
        if let Err(error) = result {
            report.error.get_or_insert(error);
            return;
        }
        if stop != 0 {
            return;
        }
        thread::sleep(POLL);
    }
}

/// The body of one source thread, with COM initialised.
fn capture(
    kind: SourceKind,
    path: &Path,
    origin_hns: i64,
    stop_hns: &AtomicI64,
    ready: &Sender<Result<(), AudioError>>,
) -> Option<Report> {
    let opened = open(kind).and_then(|stream| {
        let sink = Sink::create(path).map_err(io_error)?;
        Ok((stream, sink))
    });
    let (stream, mut sink) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            let _ = ready.send(Err(error));
            return None;
        }
    };
    let _ = ready.send(Ok(()));
    let mut report = Report::empty(kind, stream.device.clone(), path.to_path_buf());
    record(&stream, &mut sink, origin_hns, stop_hns, &mut report);
    // Releases the device before the result is handed over.
    let _ = stream.client.stop_stream();
    report.frames = sink.line.written;
    report.gaps = sink.line.gaps;
    report.gap_frames = sink.line.gap_frames;
    report.corrected_frames = sink.line.corrected_frames;
    report.peak = sink.peak;
    report.rms = (sink.square_sum / (report.frames.max(1) as f64 * CHANNELS as f64)).sqrt();
    Some(report)
}

fn source_thread(
    kind: SourceKind,
    path: PathBuf,
    origin_hns: i64,
    stop_hns: Arc<AtomicI64>,
    ready: Sender<Result<(), AudioError>>,
    done: Sender<Report>,
) {
    if let Err(error) = wasapi::initialize_mta().ok() {
        let _ = ready.send(Err(AudioError::Other(error.to_string())));
        return;
    }
    let report = capture(kind, &path, origin_hns, &stop_hns, &ready);
    // SAFETY: balances the call above; every COM object was dropped inside `capture`.
    unsafe { wasapi::deinitialize() };
    if let Some(report) = report {
        let _ = done.send(report);
    }
}

struct Source {
    kind: SourceKind,
    path: PathBuf,
    done: Receiver<Report>,
}

/// The running audio sources of one recording. Dropping it stops them and deletes their files.
pub struct Session {
    /// Wall-clock time of frame 0 of every file.
    pub origin_unix: f64,
    origin_hns: i64,
    stop_hns: Arc<AtomicI64>,
    sources: Vec<Source>,
    files: Vec<PathBuf>,
}

impl Session {
    /// Opens every requested device; if one fails, nothing stays open.
    pub fn start(kinds: &[SourceKind], folder: &Path, id: &str) -> Result<Self, String> {
        let mut session = Self::empty();
        for &kind in kinds {
            session.add(kind, folder, id)?;
        }
        Ok(session)
    }

    /// Opens every device that can be opened; the second value says why the others not.
    pub fn start_available(kinds: &[SourceKind], folder: &Path, id: &str) -> (Self, Vec<String>) {
        let mut session = Self::empty();
        let errors = kinds
            .iter()
            .filter_map(|&kind| session.add(kind, folder, id).err())
            .collect();
        (session, errors)
    }

    fn empty() -> Self {
        let origin_hns = now_hns();
        Self {
            origin_unix: unix_now(),
            origin_hns,
            stop_hns: Arc::new(AtomicI64::new(0)),
            sources: Vec::new(),
            files: Vec::new(),
        }
    }

    fn add(&mut self, kind: SourceKind, folder: &Path, id: &str) -> Result<(), String> {
        let path = pcm_path(folder, id, kind);
        let (ready_tx, ready) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        let stop = Arc::clone(&self.stop_hns);
        let target = path.clone();
        let origin_hns = self.origin_hns;
        self.files.push(path.clone());
        thread::Builder::new()
            .name(format!("audio-{}", kind.file_name()))
            .spawn(move || source_thread(kind, target, origin_hns, stop, ready_tx, done_tx))
            .map_err(|error| AudioError::Other(error.to_string()).message(kind))?;
        match ready.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => {
                self.sources.push(Source { kind, path, done });
                Ok(())
            }
            Ok(Err(error)) => Err(error.message(kind)),
            Err(_) => {
                let error = AudioError::Other("the device did not respond.".into());
                Err(error.message(kind))
            }
        }
    }

    /// Whether this source is being recorded.
    pub fn has(&self, kind: SourceKind) -> bool {
        self.sources.iter().any(|source| source.kind == kind)
    }

    /// Stops all sources at the same instant and waits, for a bounded time, for their files.
    pub fn stop(&mut self) -> Vec<Report> {
        let _ = self
            .stop_hns
            .compare_exchange(0, now_hns(), Ordering::SeqCst, Ordering::SeqCst);
        let expected = frames_from_hns(self.stop_hns.load(Ordering::SeqCst) - self.origin_hns);
        self.sources
            .drain(..)
            .map(|source| {
                source
                    .done
                    .recv_timeout(CLOSE_TIMEOUT)
                    .unwrap_or_else(|error| {
                        let detail = match error {
                            RecvTimeoutError::Timeout => "the device did not stop in time.",
                            RecvTimeoutError::Disconnected => "the capture thread failed.",
                        };
                        let mut report =
                            Report::empty(source.kind, "Unknown device".into(), source.path);
                        report.expected_frames = expected.max(0) as u64;
                        report.error = Some(AudioError::Other(detail.into()));
                        report
                    })
            })
            .collect()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
        for file in &self.files {
            let _ = std::fs::remove_file(file);
        }
    }
}

pub fn pcm_path(folder: &Path, id: &str, kind: SourceKind) -> PathBuf {
    folder.join(format!("{PCM_PREFIX}{id}-{}.pcm", kind.file_name()))
}

/// A stretch of one PCM file, or silence, for `join`.
pub struct Piece<'a> {
    pub file: Option<&'a Path>,
    /// Frames of the file to leave out; negative puts that much silence in front.
    pub skip: i64,
    /// The length of the stretch in the output.
    pub frames: u64,
}

/// Writes the pieces one after another. A file that is too short is padded with silence.
pub fn join(pieces: &[Piece], output: &Path) -> io::Result<()> {
    let mut target = BufWriter::new(File::create(output)?);
    let bytes = |frames: u64| frames * BYTES_PER_FRAME as u64;
    for piece in pieces {
        let mut left = bytes(piece.frames);
        let lead = bytes(piece.skip.min(0).unsigned_abs()).min(left);
        left -= io::copy(&mut io::repeat(0).take(lead), &mut target)?;
        if let Some(file) = piece.file {
            let mut source = File::open(file)?;
            source.seek(SeekFrom::Start(bytes(piece.skip.max(0) as u64)))?;
            left -= io::copy(&mut source.take(left), &mut target)?;
        }
        io::copy(&mut io::repeat(0).take(left), &mut target)?;
    }
    target.flush()
}

/// Deletes PCM files left by a crash. Files of a running recording cannot be deleted.
pub fn remove_stale_files(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(PCM_PREFIX) && name.ends_with(".pcm") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKET: u64 = 480;

    #[test]
    fn a_late_first_packet_is_preceded_by_silence() {
        let mut line = Timeline::default();
        let placement = line.place(Some(300), PACKET, false);
        assert_eq!(placement.silence, 300);
        assert_eq!(line.written, 300 + PACKET);
    }

    #[test]
    fn a_first_packet_from_before_the_origin_is_cut() {
        let mut line = Timeline::default();
        assert_eq!(line.place(Some(-100), PACKET, false).skip, 100);
        assert_eq!(line.written, PACKET - 100);
    }

    #[test]
    fn a_gap_is_filled_and_small_jitter_is_ignored() {
        let mut line = Timeline::default();
        line.place(Some(0), PACKET, false);
        assert_eq!(line.place(Some(500), PACKET, false), Placement::default());
        let placement = line.place(Some(10_000), PACKET, false);
        assert_eq!(placement.silence, 10_000 - 960);
        assert_eq!(line.written, 10_000 + PACKET);
        assert_eq!(line.gaps, 1);
    }

    #[test]
    fn overlapping_and_backward_timestamps_drop_frames() {
        let mut line = Timeline::default();
        line.place(Some(0), 4800, false);
        assert_eq!(line.place(Some(3000), 4800, false).skip, 1800);
        assert_eq!(line.written, 7800);
        let placement = line.place(Some(0), PACKET, false);
        assert_eq!(placement.skip, PACKET);
        assert_eq!(line.written, 7800);
    }

    #[test]
    fn timestamps_that_stay_behind_do_not_silence_the_source_forever() {
        let mut line = Timeline::default();
        line.place(Some(0), 96_000, false);
        for packet in 0..300 {
            line.place(Some(packet * 480), PACKET, false);
        }
        assert!(line.written > 96_000 + 150 * PACKET);
    }

    #[test]
    fn unusable_timestamps_append() {
        let mut line = Timeline::default();
        line.place(None, PACKET, false);
        assert_eq!(line.place(None, PACKET, true), Placement::default());
        assert_eq!(line.written, 2 * PACKET);
    }

    #[test]
    fn a_long_pause_is_filled_while_it_lasts() {
        let mut line = Timeline::default();
        line.place(Some(0), PACKET, false);
        assert_eq!(line.idle(1000), 0);
        let hour = 3600 * i64::from(SAMPLE_RATE);
        assert_eq!(line.idle(hour), hour as u64 - 24_000 - PACKET);
        line.idle(hour + 480);
        // The first packet after the pause lands exactly where its timestamp says.
        line.place(Some(hour), PACKET, true);
        assert_eq!(line.written, hour as u64 + PACKET);
        assert_eq!(line.gaps, 1);
    }

    /// One hour of 10 ms packets from a device whose clock is off by `ppm`.
    fn drift(ppm: f64) -> (Timeline, i64) {
        let mut line = Timeline::default();
        let mut worst = 0;
        for packet in 0..360_000u64 {
            let at = ((packet * PACKET) as f64 * (1.0 + ppm / 1e6)).round() as i64;
            worst = worst.max((at - line.written as i64).abs());
            line.place(Some(at), PACKET, false);
        }
        (line, worst)
    }

    #[test]
    fn drift_in_both_directions_stays_bounded_without_gaps() {
        for ppm in [500.0, -500.0, 100.0, -100.0] {
            let (line, worst) = drift(ppm);
            assert!(worst <= GAP_FRAMES, "{ppm} ppm: {worst}");
            assert_eq!(line.gaps, 0, "{ppm} ppm");
            let expected = 360_000.0 * 480.0 * ppm.abs() / 1e6;
            assert!((line.corrected_frames as f64 - expected).abs() < 1000.0);
        }
    }

    #[test]
    fn an_exact_clock_is_never_corrected() {
        assert_eq!(drift(0.0).0.corrected_frames, 0);
    }

    #[test]
    fn finishing_pads_or_cuts_to_the_stop_time() {
        let mut line = Timeline::default();
        line.place(Some(0), PACKET, false);
        assert_eq!(line.finish(1000), 1000 - PACKET);
        assert_eq!(line.written, 1000);
        assert_eq!(line.finish(600), 0);
        assert_eq!(line.written, 600);
    }

    #[test]
    fn stretching_adds_or_removes_whole_frames() {
        let samples: Vec<f32> = (0..20).map(|value| value as f32).collect();
        assert_eq!(stretch(&samples, 0), samples);
        let shorter = stretch(&samples, -1);
        assert_eq!(shorter.len(), 18);
        assert!(shorter.chunks(2).all(|frame| frame[1] == frame[0] + 1.0));
        assert_eq!(stretch(&samples, 1).len(), 22);
    }

    #[test]
    fn joined_sound_takes_each_stretch_and_pads_what_is_missing() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-join-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("in.pcm");
        let frames: Vec<u8> = (1..=4u8).flat_map(|n| [n; BYTES_PER_FRAME]).collect();
        std::fs::write(&file, frames).unwrap();
        let output = folder.join("out.pcm");
        let piece = |file, skip, frames| Piece { file, skip, frames };
        join(
            &[
                piece(Some(file.as_path()), 1, 2),
                piece(None, 0, 1),
                piece(Some(file.as_path()), -1, 3),
                piece(Some(file.as_path()), 3, 2),
            ],
            &output,
        )
        .unwrap();
        let joined: Vec<u8> = std::fs::read(&output)
            .unwrap()
            .chunks(BYTES_PER_FRAME)
            .map(|frame| frame[0])
            .collect();
        assert_eq!(joined, [2, 3, 0, 0, 1, 2, 4, 0]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn errors_are_named_by_kind() {
        assert_eq!(classify(0x8007_0490_u32 as i32, ""), AudioError::NoDevice);
        assert_eq!(
            classify(0x8007_0005_u32 as i32, ""),
            AudioError::AccessDenied
        );
        assert_eq!(classify(0x8889_0004_u32 as i32, ""), AudioError::DeviceLost);
        assert_eq!(classify(1, "x"), AudioError::Other("x".into()));
        assert!(AudioError::NoDevice
            .message(SourceKind::Microphone)
            .starts_with("No microphone was found"));
        assert!(AudioError::AccessDenied
            .message(SourceKind::Microphone)
            .contains("Let desktop apps access your microphone"));
    }

    #[test]
    fn clock_units_convert_to_frames() {
        assert_eq!(frames_from_hns(10_000_000), 48_000);
        assert_eq!(frames_from_hns(-100_000), -480);
    }
}
