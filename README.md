# Windows Snipping Recorder

A **local-only** screen capture and recording utility for **Windows 10 and Windows 11**. The app is called SnipRecord.

**Status: beta (0.2.0-beta.3).** PNG screenshots and MP4 screen recording with optional system audio work. Microphone recording is implemented but **not yet tested with a real microphone**. Annotation, history, settings and hotkeys are not implemented.

The audio described here is in the source code and is not part of the 0.2.0-beta.3 release.

## What works

- **Region capture** on the primary display. Press Esc or right click to cancel.
- **Window capture**, chosen from a list of open windows.
- **Full-screen capture** of the primary display.
- A capture delay of 3, 5 or 10 seconds.
- Preview of the latest capture, and copy to the clipboard.
- **MP4 recording** of the whole desktop (all monitors) at up to 30 FPS, using an FFmpeg that you install.
- **System audio** (on by default) and **microphone** (off every time the app starts) in the recording, each with its own switch. With both on, they are mixed into one AAC track. The microphone is opened only while you record with its switch on. Microphone recording is implemented but not yet tested with a real device.

Captures are saved automatically as PNG files in `Pictures\SnipRecord\captures`. Recordings are saved in `Pictures\SnipRecord\recordings`.

## Not implemented

- Annotation.
- History, settings, hotkeys and a tray icon.
- Recording a single region or window.
- Choosing a monitor.

## Limitations

- Screenshots use Windows GDI and `PrintWindow`, not Windows Graphics Capture.
- Sound comes from the Windows default devices at the moment recording starts. If you switch to another device during a recording, the app does not follow it. If the device is disconnected, the video continues and the rest of that source is silent, with a warning.
- Sound is added after you press Stop, so long recordings take longer to save. Closing the app while recording saves first, and the process stays until that is done.
- During a recording, the video is in `recording-<time>.video.mp4` and any raw audio is in the app cache folder (about 1.4 GB per hour per source). Saving needs free disk space for a second copy of the video. If adding the sound fails, you keep the video without sound.
- If FFmpeg stops by itself (for example it crashes or the disk is full), the recording ends and the app says what was saved. The last few seconds are lost. A recording that is only a few seconds old may have no usable video; then only the sound is saved, as `.m4a`. If SnipRecord itself crashes, the `.video.mp4` file is left behind and can usually be played.
- DRM or otherwise protected content is not specially detected. It can come out black, without an error message.
- Installers are unsigned, so Windows SmartScreen may warn before running them.
- Tested on Windows 11 at 100% display scale. 150% scale was only simulated in the WebView. Not tested on Windows 10 or on a clean machine. Recording with more than one monitor has not been tested.

## Privacy

The app has no account, cloud upload, share link or telemetry, and captures and recordings stay on your PC until you delete them. The installer may download Microsoft's WebView2 Runtime if it is missing.

## Requirements

- Windows 10 or Windows 11.
- WebView2 Runtime (preinstalled on Windows 11).
- For recording only: [FFmpeg](https://ffmpeg.org/download.html) with `libx264` (version 4.4 or newer for sound), available on `PATH`. Restart SnipRecord after installing it.

## Building from source

You need:

- [Node.js](https://nodejs.org) 22 LTS (or 20.19+) and npm.
- The stable **Rust** toolchain via [rustup](https://rustup.rs), with `cargo` on `PATH`.
- **Microsoft C++ Build Tools** with the "Desktop development with C++" workload.

```bash
npm ci                 # install locked dependencies
npm run tauri:dev      # run the desktop application
npm run tauri:build    # create the NSIS installer in src-tauri/target/release/bundle/nsis
```

`npm run dev` shows the interface in a browser, but capture and recording work only in the desktop application.

To test audio capture without the app (run in `src-tauri`): `cargo run --example audio_probe -- <system|mic|both> <seconds> [output folder]`.

Checks run by CI:

```bash
npm run build
cd src-tauri
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

## Releases

Pushing a `v*` tag runs the release workflow. The tag must match the version in `package.json`, `tauri.conf.json` and `Cargo.toml`. The workflow publishes the installer and `SHA256SUMS.txt`. Tags containing `-` are marked as pre-releases.

To check a download in PowerShell, compare the output of `Get-FileHash <installer>` with the value in `SHA256SUMS.txt`.

## Roadmap

1. Test microphone recording with real devices.
2. Hotkeys, tray icon, history and settings.
3. Annotation.
4. v1.0.

See the [product brief](docs/product-brief.md) and [acceptance criteria](docs/acceptance-criteria.md).

## Project layout

```
src/            React + TypeScript interface
src-tauri/      Tauri + Rust capture, recording and audio
docs/           product brief, acceptance criteria
.github/        CI, release and secret-scan workflows, issue templates
```

## Contributing & security

- [CONTRIBUTING.md](CONTRIBUTING.md) — how to build, test, and submit changes. PRs that add cloud upload, accounts, or telemetry will be closed.
- [SECURITY.md](SECURITY.md) — how to report a vulnerability.

## License

MIT — see [LICENSE](LICENSE).
