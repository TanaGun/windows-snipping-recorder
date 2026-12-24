# Windows Snipping Recorder

A **local-only** screen capture and recording utility for **Windows 10 and Windows 11**. The app is called SnipRecord.

**Status: beta (0.2.0-beta.3).** PNG screenshots and silent MP4 screen recording work. Audio, annotation, history, settings and hotkeys are not implemented.

## What works

- **Region capture** on the primary display. Press Esc or right click to cancel.
- **Window capture**, chosen from a list of open windows.
- **Full-screen capture** of the primary display.
- A capture delay of 3, 5 or 10 seconds.
- Preview of the latest capture, and copy to the clipboard.
- **MP4 recording** of the whole desktop (all monitors) at 30 FPS, **without sound**, using an FFmpeg that you install.

Captures are saved automatically as PNG files in `Pictures\SnipRecord\captures`. Recordings are saved in `Pictures\SnipRecord\recordings`.

## Not implemented

- System audio and microphone.
- Annotation.
- History, settings, hotkeys and a tray icon.
- Recording a single region or window.
- Choosing a monitor.

## Limitations

- Screenshots use Windows GDI and `PrintWindow`, not Windows Graphics Capture.
- DRM or otherwise protected content is not specially detected. It can come out black, without an error message.
- Installers are unsigned, so Windows SmartScreen may warn before running them.
- Tested on Windows 11 at 100% display scale. 150% scale was only simulated in the WebView. Not tested on Windows 10 or on a clean machine. Recording with more than one monitor has not been tested.

## Privacy

The app has no account, cloud upload, share link or telemetry, and captures and recordings stay on your PC until you delete them. The installer may download Microsoft's WebView2 Runtime if it is missing.

## Requirements

- Windows 10 or Windows 11.
- WebView2 Runtime (preinstalled on Windows 11).
- For recording only: [FFmpeg](https://ffmpeg.org/download.html) with `libx264`, available on `PATH`. Restart SnipRecord after installing it.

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

1. System audio and microphone.
2. Hotkeys, tray icon, history and settings.
3. Annotation.
4. v1.0.

See the [product brief](docs/product-brief.md) and [acceptance criteria](docs/acceptance-criteria.md).

## Project layout

```
src/            React + TypeScript interface
src-tauri/      Tauri + Rust capture and recording
docs/           product brief, acceptance criteria
.github/        CI, release and secret-scan workflows, issue templates
```

## Contributing & security

- [CONTRIBUTING.md](CONTRIBUTING.md) — how to build, test, and submit changes. PRs that add cloud upload, accounts, or telemetry will be closed.
- [SECURITY.md](SECURITY.md) — how to report a vulnerability.

## License

MIT — see [LICENSE](LICENSE).
