# Product Brief — Windows Snipping Recorder

**Status:** Beta (0.2.0-beta.10) · **License:** MIT · **Platform:** Windows 10 & 11 only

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
- Preview and copy to the clipboard. After a capture, a preview window (unless the app window is in front) offers Copy, Show in folder and Close. New in 0.2.0-beta.6, tested on one PC at 100% scale.
- Basic editing in that window (crop, pen, highlighter, arrow, rectangle, text, hide, undo and redo), **Save** as a new file and **Save as**. New in 0.2.0-beta.7; tested on one PC with synthetic input. Not for pictures over 50 million pixels. Unsaved edits are saved before a new capture or Quit, and are lost at sign-out. The editor has been used by hand once, on a laptop at 150% (rectangles, arrows, a cover and Thai text).
- New in 0.2.0-beta.8, tested on one PC with synthetic input only: selecting, moving, resizing, restyling and deleting what was drawn and retyping text; zoom from fit to 400%; a choice among installed fonts for text (no bold or italic, no multiple selection or rotation); the save folders at the top of the settings page and **Change folder** in the main window.
- A history page of the pictures and videos in the save folders: a grid of thumbnails beside a large view of the chosen file, with filter and delete to the Recycle Bin. The page came with 0.2.0-beta.8; its large view is new in 0.2.0-beta.9, as are the light grey-white look and the icon, tested on one PC with synthetic input only.
- Three colour modes, Light (default), Grey and Dark, chosen in Settings. New in 0.2.0-beta.10; tested on one PC with synthetic input only.
- Scrolling capture: one tall PNG of an area that scrolls (vertical only, primary display, from the current position downwards). Animated, changing, slow-loading or exactly repeating content and pop-ups can stop it early.
- MP4 recording of the desktop (all monitors) at up to 30 FPS, using an FFmpeg the user installs. A display connected during a one-display recording is not added.
- Optional system audio in the recording (on by default).
- A settings page: save folders, file name format, and system-wide keyboard shortcuts for the capture menu, the four captures and recording. Shortcuts work only while the app runs.
- A capture menu on Print Screen (changeable). While SnipRecord has the key, Print Screen no longer copies the screen by itself, and Snipping Tool may still take it. Plain Print Screen has not been seen working yet; Ctrl+Alt+S was tested by hand on one laptop.
- Optional automatic copy of pictures (off by default), a tray icon, one instance, optional start with Windows.
- A pause while the PC is locked, tested with two real locks on one laptop and with simulated notifications.

**Implemented, tested only briefly on one laptop:** microphone recording, alone or mixed with system audio (off every time the app starts).

**Not implemented:** region or window recording, choosing a monitor.

## 6. Architecture

A Tauri 2 shell hosts a React + TypeScript interface. Rust code does the native work:

- **Screenshots:** Windows GDI, and `PrintWindow` for windows. Windows Graphics Capture is not used.
- **Scrolling capture:** GDI pictures of the chosen area between mouse-wheel input (`SendInput`), joined by comparing pixel rows (`scroll.rs`). No hooks, extensions or injection into other programs.
- **Recording:** an external FFmpeg process with H.264 output. The input is `ddagrab` (Desktop Duplication) with exactly one display that is not rotated, otherwise, or if it does not start, `gdigrab`. A lock pauses the recording (if the setting is on): FFmpeg and the audio devices are closed and each stretch is joined at Stop. A UAC prompt, the lock screen or a display mode change interrupts `ddagrab`: the audio keeps running, FFmpeg is restarted when the desktop is back, and the parts are joined at Stop without re-encoding. After 5 minutes, or if the screen size changes, the recording ends and is saved.
- **Audio:** WASAPI (loopback for system audio) in shared mode, one thread per source, written as raw PCM to the app cache. Packet timestamps keep it on the clock. After Stop, FFmpeg aligns it with the measured time of the first video frame and adds it as AAC without re-encoding the video.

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
| 2 | v1.0 |

## 9. Risks & open questions

- Audio/video sync was measured on one PC with recordings of up to 290 seconds and on one laptop with recordings of up to 72 seconds. Hours-long recordings and audio device changes during a recording have not been tested.
- On one test PC (1280x1024) the app recorded 22 to 24 different frames per second with `gdigrab` and 27 to 30 with `ddagrab`; on one laptop (1920x1200) 21 to 23 and 30. UAC prompts have not been tested with `ddagrab`.
- The pause on lock has been tried with real locks on two PCs only, never with a microphone. How long after locking Windows reports it is not measured; one second before the report is cut off.
- Behaviour with protected content has not been surveyed.
- Recording performance on mid-range hardware has not been measured.
- Installers are unsigned, so SmartScreen may warn.
- Tested on Windows 11 at 100% scale; at 150% only scrolling capture and short recordings, on one laptop. Not tested on Windows 10 or a clean machine.

Measured against the [acceptance criteria](acceptance-criteria.md).
