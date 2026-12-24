# Product Brief — Windows Snipping Recorder

**Status:** Beta (0.2.0-beta.3) · **License:** MIT · **Platform:** Windows 10 & 11 only

## 1. Summary

Windows Snipping Recorder (SnipRecord) is a local-only screen capture and recording utility for Windows 10/11 with a simple, Snipping Tool style interface. It has no account, cloud, share links or telemetry.

## 2. Problem & motivation

Users who want to capture or record part of their work locally should have an open-source, Windows-native option that does not push them to a cloud service, an account or a subscription.

## 3. Goals

- One-click capture of a screen region, window or display.
- Capture of content longer than the screen as one image.
- Screen recording with system audio and/or microphone.
- Local file storage only.
- Clear, readable error messages.
- Open source, so that the privacy claims can be checked in the code.

## 4. Non-goals

- Cloud storage, sharing or sync.
- Accounts or licensing servers.
- Telemetry, analytics or crash reporting.
- macOS or Linux support.
- Video editing and effects.

## 5. Current state

**Works:**

- Region (primary display), window and full-screen PNG capture, with a delay.
- Preview and copy to the clipboard.
- Scrolling capture: one tall PNG of an area that scrolls (vertical only, primary display, from the current position downwards). Animated, changing, slow-loading or exactly repeating content and pop-ups can stop it early.
- MP4 recording of the desktop (all monitors) at up to 30 FPS, using an FFmpeg the user installs.
- Optional system audio in the recording (on by default).

**Implemented, not yet tested with a real device:** microphone recording, alone or mixed with system audio (off every time the app starts).

**Not implemented:** annotation, history, settings, hotkeys, tray icon, region or window recording, choosing a monitor.

## 6. Architecture

A Tauri 2 shell hosts a React + TypeScript interface. Rust code does the native work:

- **Screenshots:** Windows GDI, and `PrintWindow` for windows. Windows Graphics Capture is not used.
- **Scrolling capture:** GDI pictures of the chosen area between mouse-wheel input (`SendInput`), joined by comparing pixel rows (`scroll.rs`). No hooks, extensions or injection into other programs.
- **Recording:** an external FFmpeg process (`gdigrab` input, H.264 output).
- **Audio:** WASAPI (loopback for system audio) in shared mode, one thread per source, written as raw PCM to the app cache. Packet timestamps keep it on the clock. After Stop, FFmpeg aligns it with the first video frame and adds it as AAC without re-encoding the video.

DRM or otherwise protected content is not specially detected and can come out black. The app does not attempt to bypass any protection.

## 7. Privacy principles (binding)

1. Screen content stays in memory and on the local disk.
2. Any future network feature must be explicit, documented and opt-in.
3. Privacy claims must be verifiable from the source.

The installer may download Microsoft's WebView2 Runtime if it is missing.

## 8. Roadmap

| Order | Scope |
|---|---|
| 1 | Audio: test the microphone, long recordings and device changes |
| 2 | Hotkeys, tray icon, history and settings |
| 3 | Annotation |
| 4 | v1.0 |

## 9. Risks & open questions

- Audio/video sync was measured only on one PC with recordings of about 75 seconds. Long recordings and audio device changes during a recording have not been tested.
- Behaviour with protected content has not been surveyed.
- Recording performance on mid-range hardware has not been measured.
- Installers are unsigned, so SmartScreen may warn.
- Tested on Windows 11 at 100% scale, with 150% only simulated in the WebView. Not tested on Windows 10 or a clean machine.

Measured against the [acceptance criteria](acceptance-criteria.md).
