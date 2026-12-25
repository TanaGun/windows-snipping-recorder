# Windows Snipping Recorder

A **local-only** screen capture and recording utility for **Windows 10 and Windows 11**. The app is called SnipRecord.

**Status: beta (0.2.0-beta.4).** PNG screenshots and MP4 screen recording with optional system audio work, and there is a settings page for save folders and keyboard shortcuts. Microphone recording has only been tested briefly, on one laptop. Annotation, history and a tray icon are not implemented.

## What works

- **Region capture** on the primary display. Press Esc or right click to cancel.
- **Window capture**, chosen from a list of open windows.
- **Full-screen capture** of the primary display.
- **Scrolling capture** of content longer than the screen, such as a web page, as one tall PNG. Drag over the area that scrolls; SnipRecord scrolls down by itself. Esc stops and saves what was captured.
- A capture delay of 3, 5 or 10 seconds.
- Preview of the latest capture, and copy to the clipboard.
- **MP4 recording** of the whole desktop (all monitors) at up to 30 FPS, using an FFmpeg that you install. With exactly one display that is not rotated, FFmpeg captures with `ddagrab` (Desktop Duplication); otherwise, and if `ddagrab` does not start, with the slower `gdigrab`.
- **System audio** (on by default) and **microphone** (off every time the app starts) in the recording, each with its own switch. With both on, they are mixed into one AAC track. The microphone is opened only while you record with its switch on. Microphone recording was tested with the built-in microphone of one laptop, in recordings of a few seconds.

Captures are saved automatically as PNG files, by default in `Pictures\SnipRecord\captures`. Recordings go by default to `Pictures\SnipRecord\recordings`.

## Settings

The gear button opens the settings page. Settings are kept in `settings.json` in `%APPDATA%\com.tanagun.windows-snipping-recorder`. If that file is damaged, the defaults are used, a notice says so and the damaged file is kept under another name.

### Save folders

Pictures and recordings each have a folder, with **Change**, **Open folder** and **Use default**. A folder is accepted only if SnipRecord can create and remove a file in it. New files go directly into it; files already saved are not moved. A change during a recording applies to the next one.

If a chosen folder is not available (for example a removed USB stick), a capture or recording does not start and the app says why. If a finished picture cannot be written there, it is saved in the default folder and a notice says so.

### Keyboard shortcuts

Shortcuts work system-wide, **only while SnipRecord is open**, also when it is minimised.

| Action | Default |
|---|---|
| Region | Ctrl+Alt+1 |
| Active window | Ctrl+Alt+2 |
| Full screen | Ctrl+Alt+3 |
| Scrolling | Ctrl+Alt+4 |
| Start / stop recording | Ctrl+Alt+5 |

Each can be changed, cleared or reset. A combination needs Ctrl, Alt or Win; function keys and Print Screen also work alone, F12 does not. A shortcut does what the button does, with the same delay and sound switches. **Active window** captures the window in front without the list; if SnipRecord itself is in front, it takes the next window behind it. During a capture or while a recording starts or saves, shortcuts are ignored. While recording, the window title and taskbar show it.

## Not implemented

- Annotation.
- History and a tray icon.
- Recording a single region or window.
- Choosing a monitor.

## Limitations

- A shortcut that another program or Windows already holds cannot be used; SnipRecord says so and marks it in Settings. Programs that run as administrator, and games that read the keyboard directly, may keep shortcuts from arriving; this was not tested.
- On Windows 11, Print Screen may open Snipping Tool even though SnipRecord accepted it. Windows has a setting for this under Accessibility, Keyboard; the effect of turning it off was not tested.
- Shortcut names follow the US layout's key positions. Only synthetic key presses were used in tests; keyboard layouts other than the test PC's were not tried. On layouts with AltGr, a Ctrl+Alt shortcut can collide with typing a character.
- A capture started by shortcut while SnipRecord is minimised brings its window back to show the result.
- Scrolling capture is vertical only, works on the primary display, and goes only downwards from the current position (scroll to the top first to get a whole page). The area must be at least 120 x 160 pixels.
- It stops early, with a notice, when it cannot join two pictures reliably, for example with animated or changing content (carousels, video, rotating ads, feeds that insert items while you scroll), a pop-up over the page, content that loads slowly (images that appear more than about half a second late) or content that repeats exactly. Close pop-ups and permission requests before you start: a browser permission request over the area stops it at once. Endless pages run until the height limit (30,000 px, less for very wide areas) or Esc. Check the result of important captures.
- A bar, box or button that floats over the lower half of the area is kept once, at the end of the picture. One that floats higher up can appear more than once.
- The pointer waits outside the area and is moved over it only to turn the wheel, so links and hover effects stay quiet. If you select the whole screen there is no outside, and they can show.
- Leave the scrollbar out of the selected area; it is drawn into every joined part.
- A header that starts to stick is not repeated, but a sticky side column can appear more than once or be cut.
- Where a page reflows while it scrolls (or an ad grows above what was already captured), the result can differ by some pixels, or by the height of that ad, at that place. Side-by-side columns that are a pixel or two apart are joined in blank space; without blank space there, it stops.
- Real pages tested in Chrome on one Windows 11 PC. At 100% and 150% browser scale: English Wikipedia, MDN, GitHub, Hacker News and the Rust blog reached the end or the height limit. At 150% also: Blognone reached the end; Pantip once reached the end and in other runs stopped after 10,000 to 18,000 px, where the feed changed while scrolling; Sanook reached the end once and stopped after about 1,500 px in other runs, at content that changed (with its permission request blocked; with the request on screen it stops at the first step); Thai Wikipedia stopped after about 11,000 px, where Chrome changed how it draws the text; JIB stopped after about 1,500 px at changing content; Thai PBS stopped at the first step behind a pop-up. Live sites change, so this can differ on another day. Other browsers and programs are untested.
- Moving the mouse or switching windows stops it, and what was captured is saved. A small window of the same program that does not cover the area does not stop it. It does not scroll programs that run as administrator.
- A window that stays on top of the area appears in the picture.
- Images over 50 million pixels are saved but cannot be copied.
- Screenshots use Windows GDI and `PrintWindow`, not Windows Graphics Capture.
- With one display, a display connected during a recording is not added to it.
- With `ddagrab`, a change of display mode interrupts the picture, and so does the lock screen; according to Windows a UAC prompt and Ctrl+Alt+Del do too. SnipRecord keeps recording sound, holds the picture still and goes on when the screen can be captured again. If the desktop stays away for 5 minutes, or the screen size or rotation changes, the recording ends and what was recorded is saved. If you press Stop or close the app before the desktop is back, or the recording ends during the gap, the file ends where the picture was lost, without the sound recorded after that. A display mode reset was tested on one PC, and locking and signing in again once on a laptop; the UAC prompt and Ctrl+Alt+Del were not.
- **Locking the PC does not pause a recording.** In the lock test, sound continued and the picture stood still for about 1.5 seconds at each end, but frames were recorded in between. What they show was not examined, so assume that the lock screen can be in the video. Stop the recording before you lock the PC if that matters.
- Different screen frames per second in the file, measured on one test PC (1280x1024) with a 60 FPS clip playing: about 22 to 24 with `gdigrab` and 27 to 30 with `ddagrab`. On a laptop (1920x1200) the app recorded about 21 to 23 with `gdigrab` and 30 with `ddagrab`.
- With `ddagrab` the sound runs slightly ahead of the picture: on average about 0.06 s on the test PC and 0.04 s on the laptop. In eight 290 s recordings of the final version on the test PC, two had a moment beyond 0.1 s (0.11 s and 0.42 s). In later runs the whole PC stalled for about half a second at times, which a second recorder saw too; whether that caused the 0.42 s is not known.
- Sound comes from the Windows default devices at the moment recording starts. If you switch to another device during a recording, the app does not follow it. If the device is disconnected, the video continues and the rest of that source is silent, with a warning.
- Sound is added after you press Stop, so long recordings take longer to save. Closing the app while recording saves first, and the process stays until that is done.
- During a recording, the video is in `recording-<time>.video.mp4` (after an interruption also `.video-2.mp4` and so on, joined when you press Stop) and any raw audio is in the app cache folder (about 1.4 GB per hour per source). Saving needs free disk space for a second copy of the video. If adding the sound fails, you keep the video without sound.
- If FFmpeg stops by itself (for example it crashes or the disk is full), the recording ends and the app says what was saved. The last few seconds are lost. A recording that is only a few seconds old may have no usable video; then only the sound is saved, as `.m4a`. If SnipRecord itself crashes, the `.video.mp4` files are left behind and can usually be played.
- DRM or otherwise protected content is not specially detected. It can come out black, without an error message.
- Installers are unsigned, so Windows SmartScreen may warn before running them.
- Tested on Windows 11 at 100% display scale. At 150%, scrolling capture and short recordings were tested on one laptop; the rest was only simulated in the WebView. Not tested on Windows 10 or on a clean machine. Recording with more than one monitor, on a rotated display or on a PC with two graphics adapters has not been tested.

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

1. Test microphone recording with more devices and longer recordings.
2. Tray icon and history.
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
