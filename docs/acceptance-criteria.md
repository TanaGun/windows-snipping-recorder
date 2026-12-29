# Acceptance Criteria — Windows Snipping Recorder

Legend: ✅ Met · 🚧 Partly met or not fully verified · ⬜ Not implemented

"Met" means met on the tested setup: Windows 11 at 100% display scale, and for scrolling capture and recording also one laptop at 150%. Otherwise 150% was only simulated in the WebView. Nothing has been tested on Windows 10 or on a clean machine.

## A. Screenshots

| ID | Criterion | Status |
|---|---|---|
| C-01 | Region capture on the primary display saves the selected rectangle as PNG. | ✅ |
| C-02 | Window capture saves a chosen window as PNG. | ✅ |
| C-03 | Full-screen capture saves the primary display as PNG. | ✅ |
| C-04 | A delay can be set before a capture. | ✅ |
| C-05 | The latest capture is previewed and can be copied to the clipboard. | ✅ |
| C-06 | The user can choose which monitor to capture. | ⬜ |
| C-07 | A capture can be annotated: crop, pen, highlighter, arrow, rectangle, text and hide, with undo and redo, at the picture's own resolution. | 🚧 (in the preview window only; saved pixels checked for every tool on one PC with synthetic input; IME simulated; 150% emulated or forced in the WebView; used by hand once, on a laptop at 150%: rectangles, arrows, a cover and Thai text) |
| C-08 | Protected content yields an explicit error. | ⬜ (not detected; it can come out black) |
| C-09 | Scrolling capture saves content longer than the screen as one PNG, with every row once and in order. | 🚧 (Chrome only: local test pages; five public pages at 100% and 150% browser scale reach the end or the height limit; at 150% also Blognone complete, Pantip, Sanook, Thai Wikipedia and JIB partly, where content changes, and Thai PBS not past its pop-up; reflowing pages can gain or lose pixels; other programs untested; vertical, primary display, from the current position) |
| C-10 | Sticky headers and footers appear once. | 🚧 (unit tests, one local test page and public pages; sticky side columns can repeat) |
| C-11 | When pictures cannot be joined reliably, scrolling stops, saves the certain part and says so. | 🚧 (unit tests, one slow-loading page and public pages with changing content or pop-ups) |
| C-12 | Esc, mouse movement or another window in front stops scrolling and saves what was captured. | 🚧 (Esc and mouse movement tested; a permission request seen once on a public page; another program in front by source review) |
| C-13 | A shortcut (Print Screen by default) opens a menu of capture modes, usable by mouse and keyboard; neither the menu nor the app window is in a picture. | 🚧 (Ctrl+Print Screen by synthetic presses on one PC at 100%, Ctrl+Alt+S pressed by hand on one laptop at 150%, with the window open and in the tray; plain Print Screen never opened it so far: another program held the key on one PC) |
| C-14 | A picture is copied to the clipboard only on request, or automatically if that is turned on (off by default); if an automatic copy fails, the picture is still saved and the user is told. | 🚧 (no copy by default, Copy, Ctrl+C, automatic copy and a stored choice tested; the over-50-million-pixel rule by unit test only; a failing clipboard not tested) |
| C-15 | File names follow a chosen date and time format and never overwrite a file. | ✅ |
| C-16 | After a capture a preview window offers Copy, Show in folder and Close, unless the app window is in front; it is in no picture or recording and can be turned off. | 🚧 (one PC with one display at 100%, synthetic input; 150% simulated in the WebView; by hand only as far as the use of the editor in C-07) |
| C-17 | **Save** writes the edited picture as a new file that never replaces one; **Save as** writes where the user chooses in the Windows dialog and leaves an existing file intact if it fails; both say where, and why if they fail. | 🚧 (new, replace yes and no, cancel, a held file, a folder without write access, a chosen folder that is gone; one PC, dialog answered by window messages) |
| C-18 | What **Hide** covered is not in the saved or copied picture, and the user is told that the original still has it. | ✅ |
| C-19 | Unsaved edits are not lost silently: Close and Esc ask; a new capture and Quit save them first; if that fails they stay and the user is told. Lost at sign-out, shutdown or a forced end. | 🚧 (all paths on one PC with synthetic input; failures simulated in the page; sign-out not tested) |
| C-20 | Editing works up to 30,000 px high and 50 million pixels; above that, or with a side over 32,767 px, **Edit** is disabled with the reason. | 🚧 (1000 x 30,000, 1600 x 30,000, 7000 x 7000 and 3840 x 2160 on one PC; low memory not tested) |
| C-21 | Drawn shapes, texts and covers can be selected, moved, resized (rectangles, covers, arrow ends), restyled, deleted and retyped, each change one Undo step, without selection marks in the result. | 🚧 (saved pixels checked for every kind on one PC with synthetic input; not used by hand) |
| C-22 | The editor zooms from fit to 400% with exact drawing at every zoom, scroll position and display scale, without more memory. | 🚧 (fit, 100%, 200% and 400% checked in saved pixels, 150% scale forced in the WebView; memory with 1600 x 30,000; not used by hand, no touchpad or pinch) |
| C-23 | Text can use an installed font, Thai stays complete, and the saved file looks like the screen. | 🚧 (fonts of one PC; screen against file for five fonts; typed text against drawn text for every listed font; not used by hand) |

## B. Recording

| ID | Criterion | Status |
|---|---|---|
| V-01 | The desktop is recorded to MP4 at up to 30 FPS, with or without audio, using a user-installed FFmpeg. | ✅ (one monitor only, with `ddagrab`; more monitors and rotated displays use `gdigrab` and are untested) |
| V-02 | A single region or window can be recorded. | ⬜ |
| V-03 | System audio is recorded in sync with video. | 🚧 (within 100 ms in six of eight 290 s recordings on one PC, the others had a moment of 108 and 423 ms; within 43 ms in 36 s and across a screen lock on one laptop; with `ddagrab` the sound runs about 40 to 60 ms ahead of the picture on average; hours-long recordings and device changes untested) |
| V-04 | Microphone audio is recorded, alone or mixed with system audio. | ✅ (built-in microphone of one laptop, recordings of a few seconds; levels were measured, sound quality was not judged) |
| V-05 | The microphone is off when the app starts and is opened only while recording with its switch on. | ✅ (source review; on one laptop Windows reported the microphone as closed after each recording) |
| V-06 | If a requested audio device cannot be opened, nothing is recorded and the reason is shown. | ✅ (missing microphone; access denied untested) |
| V-07 | If adding the sound fails, the video is kept and the user is told it has no sound. | ✅ |
| V-08 | If FFmpeg exits during a recording, the app releases the audio devices, saves what it can and shows the error without a click. | ✅ (tested by ending FFmpeg; a full disk is untested) |
| V-09 | With one upright display, a recording gets close to 30 different frames per second. | ✅ (27 to 30 on one test PC, 30 on one laptop and on one desktop PC at 2560x1440) |
| V-10 | A recording survives a temporary loss of the desktop, with sound in sync. | 🚧 (a display mode reset, simulated losses and one screen lock with sign-in; UAC prompt and Ctrl+Alt+Del untested; frames are also recorded while the PC is locked, their content was not examined) |
| V-11 | While the PC is locked, neither picture nor sound is recorded and the audio devices are closed; recording goes on after sign-in, in sync. | 🚧 (two real locks on one laptop with `ddagrab` and system audio: no foreign frame, sound within 50 ms; simulated notification: `ddagrab` and `gdigrab`, system audio and no audio, a pause of over 5 minutes; no microphone) |

## C. Desktop features

| ID | Criterion | Status |
|---|---|---|
| D-01 | A history page lists the pictures and videos of the save folders, newest first; it shows the chosen one large and edits, opens, copies, plays, reveals and deletes them (to the Recycle Bin only, after a question). | 🚧 (one PC with synthetic input, test folders and 2,000 files; refusal to delete tried on a network share, "too large for the Recycle Bin" by unit test only; waiting actions forced with an oplock held by a test program, not seen with a real player; not used by hand, no screen reader, no cloud or removable drive) |
| D-02 | Settings. | ✅ (save folders, shortcuts, file names, switches and the colour mode (Light, Grey, Dark: saved, applied at once to every window, readable by a contrast script; synthetic input on one PC, not judged by eye); kept across restarts and a damaged file tested; a folder picked by hand in the Windows dialog not tested; the save folders are at the top of the page, seen without scrolling at 960x600 and 1280x750, and **Change folder** in the main window leads there, checked with synthetic input) |
| D-03 | Global hotkeys and a tray icon. | 🚧 (tested with synthetic key presses and messages on one PC and one shortcut by hand on a laptop, where the red badge was clearly visible; the tray menu by hand not checked; plain Print Screen not seen working) |
| D-04 | Optional start with Windows, in the tray, with the microphone off. | 🚧 (Run entry and `--tray` start tested; no sign-out and sign-in) |
| D-05 | Only one instance runs; quitting or signing out finishes a running recording first. | 🚧 (second start and Quit tested; sign-out and shutdown simulated with their window messages) |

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
| R-02 | A `v*` tag builds and publishes the installer with checksums. | ✅ (used for 0.2.0-beta.9) |
| R-03 | The NSIS installer produces a working app on clean Windows 10/11. | ⬜ (not tested) |
| R-04 | Installers are code signed. | ⬜ |

## Acceptance rule

v1.0 requires every criterion in scope to be ✅ and verified on clean Windows 10 and 11 machines.
