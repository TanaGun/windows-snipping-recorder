# Acceptance Criteria — Windows Snipping Recorder

Legend: ✅ Met · 🚧 Partly met or not fully verified · ⬜ Not implemented

"Met" means met on the tested setup: Windows 11 at 100% display scale. 150% scale was only simulated in the WebView. Nothing has been tested on Windows 10 or on a clean machine.

## A. Screenshots

| ID | Criterion | Status |
|---|---|---|
| C-01 | Region capture on the primary display saves the selected rectangle as PNG. | ✅ |
| C-02 | Window capture saves a chosen window as PNG. | ✅ |
| C-03 | Full-screen capture saves the primary display as PNG. | ✅ |
| C-04 | A delay can be set before a capture. | ✅ |
| C-05 | The latest capture is previewed and can be copied to the clipboard. | ✅ |
| C-06 | The user can choose which monitor to capture. | ⬜ |
| C-07 | A capture can be annotated. | ⬜ |
| C-08 | Protected content yields an explicit error. | ⬜ (not detected; it can come out black) |

## B. Recording

| ID | Criterion | Status |
|---|---|---|
| V-01 | The desktop is recorded to MP4 at 30 FPS without audio, using a user-installed FFmpeg. | ✅ (one monitor only; more monitors untested) |
| V-02 | A single region or window can be recorded. | ⬜ |
| V-03 | System audio is recorded in sync with video. | ⬜ |
| V-04 | Microphone audio is recorded, alone or mixed with system audio. | ⬜ |

## C. Desktop features

| ID | Criterion | Status |
|---|---|---|
| D-01 | Capture history. | ⬜ |
| D-02 | Settings. | ⬜ |
| D-03 | Global hotkeys and a tray icon. | ⬜ |

## D. Privacy & data handling

| ID | Criterion | Status |
|---|---|---|
| PR-01 | Captures and recordings are written only to local folders. | ✅ |
| PR-02 | No account, cloud upload, share link or telemetry exists. | ✅ (by source review) |
| PR-03 | Captures and recordings are not committed to the repository. | ✅ (`.gitignore` and secret-scan workflow) |

## E. Platform & release

| ID | Criterion | Status |
|---|---|---|
| R-01 | The app works on Windows 10 and Windows 11. | 🚧 (Windows 11 only tested) |
| R-02 | A `v*` tag builds and publishes the installer with checksums. | 🚧 (workflow written; not yet run) |
| R-03 | The NSIS installer produces a working app on clean Windows 10/11. | ⬜ (not tested) |
| R-04 | Installers are code signed. | ⬜ |

## Acceptance rule

v1.0 requires every criterion in scope to be ✅ and verified on clean Windows 10 and 11 machines.
