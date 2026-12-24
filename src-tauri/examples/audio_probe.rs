//! Records the audio sources without the app, using the same code.
//!
//! `cargo run --example audio_probe -- <system|mic|both> <seconds> [output folder]`

use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Write},
    path::Path,
    process::ExitCode,
    thread,
    time::Duration,
};

use windows_snipping_recorder_lib::audio::{Report, Session, SourceKind, CHANNELS, SAMPLE_RATE};

fn dbfs(level: f64) -> String {
    if level > 0.0 {
        format!("{:.1}", 20.0 * level.log10())
    } else {
        "-inf".into()
    }
}

/// A float WAV copy of the PCM file. Its 32-bit sizes limit it to about three hours.
fn write_wav(pcm: &Path, wav: &Path) -> io::Result<()> {
    let data = u32::try_from(pcm.metadata()?.len())
        .ok()
        .filter(|length| *length < u32::MAX - 36)
        .ok_or_else(|| io::Error::other("too long for a WAV file"))?;
    let block = CHANNELS as u16 * 4;
    let mut file = BufWriter::new(File::create(wav)?);
    file.write_all(b"RIFF")?;
    file.write_all(&(data + 36).to_le_bytes())?;
    file.write_all(b"WAVEfmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&3u16.to_le_bytes())?; // IEEE float
    file.write_all(&(CHANNELS as u16).to_le_bytes())?;
    file.write_all(&SAMPLE_RATE.to_le_bytes())?;
    file.write_all(&(SAMPLE_RATE * u32::from(block)).to_le_bytes())?;
    file.write_all(&block.to_le_bytes())?;
    file.write_all(&32u16.to_le_bytes())?;
    file.write_all(b"data")?;
    file.write_all(&data.to_le_bytes())?;
    io::copy(&mut BufReader::new(File::open(pcm)?), &mut file)?;
    file.flush()
}

fn print(report: &Report) {
    println!("source:          {}", report.kind.label());
    println!("device:          {}", report.device);
    println!("frames written:  {}", report.frames);
    println!("expected frames: {}", report.expected_frames);
    println!("packets:         {}", report.packets);
    println!(
        "gaps filled:     {} ({} frames)",
        report.gaps, report.gap_frames
    );
    println!("drift corrected: {} frames", report.corrected_frames);
    println!("peak:            {} dBFS", dbfs(f64::from(report.peak)));
    println!("rms:             {} dBFS", dbfs(report.rms));
    let error = report
        .error
        .as_ref()
        .map_or_else(|| "none".into(), |error| error.message(report.kind));
    println!("error:           {error}");
}

fn run() -> Result<(), String> {
    const USAGE: &str = "usage: audio_probe <system|mic|both> <seconds> [output folder]";
    let args: Vec<String> = std::env::args().skip(1).collect();
    let kinds: &[SourceKind] = match args.first().map(String::as_str) {
        Some("system") => &[SourceKind::System],
        Some("mic") => &[SourceKind::Microphone],
        Some("both") => &[SourceKind::System, SourceKind::Microphone],
        _ => return Err(USAGE.into()),
    };
    let seconds: u64 = args
        .get(1)
        .and_then(|text| text.parse().ok())
        .ok_or(USAGE)?;
    let folder = std::env::temp_dir();
    let id = format!("probe-{}", std::process::id());
    let mut session = Session::start(kinds, &folder, &id)?;
    thread::sleep(Duration::from_secs(seconds));
    // The session deletes the PCM files when it is dropped, after this loop.
    for report in session.stop() {
        print(&report);
        if let Some(output) = args.get(2) {
            let wav =
                Path::new(output).join(report.path.with_extension("wav").file_name().unwrap());
            write_wav(&report.path, &wav).map_err(|error| error.to_string())?;
            println!("wav:             {}", wav.display());
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            println!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
