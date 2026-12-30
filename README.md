# Windows Snipping Recorder

A **local-only** screen capture and recording utility for **Windows 10 and Windows 11**. The app is called SnipRecord.

**Status: beta (0.2.0-beta.10).** PNG screenshots and MP4 screen recording with optional system audio work, and there is a settings page for save folders and keyboard shortcuts. Microphone recording has only been tested briefly, on one laptop. The settings page, capture menu, tray icon and pause while the PC is locked came with 0.2.0-beta.5 and were tested on two or three Windows 11 PCs. The preview after a capture, and automatic copy being off by default, came with 0.2.0-beta.6. Editing in the preview window and **Save as** came with 0.2.0-beta.7. They were tested on one PC with synthetic input, and the editor has been used by hand once, on a laptop at 150% (rectangles, arrows, a cover and Thai text). Selecting and changing what was drawn, zoom, the choice of font, **Change folder** and the **History** page came with 0.2.0-beta.8 and were tested on two PCs with synthetic input only. The large view in the history, the light look and the icon came with 0.2.0-beta.9 and were tested on two PCs, one of them at 150%, with synthetic input only. The Grey and Dark modes are new in this version and were tested on one PC with synthetic input only.

## What works

- **Region capture** on the primary display. Press Esc or right click to cancel.
- **Window capture**, chosen from a list of open windows.
- **Full-screen capture** of the primary display.
- **Scrolling capture** of content longer than the screen, such as a web page, as one tall PNG. Drag over the area that scrolls; SnipRecord scrolls down by itself. Esc stops and saves what was captured.
- **Capture menu:** one shortcut (Print Screen by default) shows a compact bar at the top centre of the primary display with Region, Window, Full screen, Scrolling, Start/Stop recording and Close. Use the mouse, keys 1 to 5, the arrow keys with Enter, or Esc. The shortcut again, or a click elsewhere, closes it. **Window** takes the window that was in front before the menu appeared. While a capture runs, the key does nothing.
- A capture delay of 3, 5 or 10 seconds.
- **Preview after a capture:** a small window shows the picture and its size, with **Edit**, **Copy** (also Ctrl+C), **Save as…**, **Show in folder** and **Close** (also Esc; in a narrow window the last two are icons). It appears after every picture unless the SnipRecord window is in front, where its own panel shows the picture with a Copy button. A new picture replaces the one shown. Closing it keeps the file. It can be turned off; a notification then says that the picture was saved.
- **Basic editing in the preview window** (button **Edit**): Crop, Pen, Highlighter, Arrow, Rectangle, Text (Thai, English, IME input) and Hide, with six colours and three thicknesses, which are also the text sizes. Undo (Ctrl+Z), Redo (Ctrl+Y or Ctrl+Shift+Z) and Discard all edits (Undo brings them back). Text ends with Esc, Ctrl+Enter or a click elsewhere; Enter starts a new line. The result has the full resolution of the picture; pixels you did not edit are unchanged.
- **Select** (in the editor): click a pen or highlighter stroke, arrow, rectangle, text or cover; the topmost one under the pointer is taken, with a tolerance of a few screen pixels. A rectangle is taken by its frame, not its inside. Drag to move it; handles resize rectangles and covers and move the ends of an arrow; the colour and thickness or text size buttons change it; Delete removes it; the arrow keys move it by 1 pixel, with Shift by 10. Double click or Enter on a text types in it again. Each change is one Undo step (a held arrow key is one). The marks of the selection are not in saved or copied pictures. **If you move or remove a cover, what was under it is visible again.**
- **Zoom** (in the editor): fit to width (the default), 100%, 150%, 200%, 300% and 400% (screen pixels for one picture pixel), with the buttons, Ctrl+wheel around the pointer, and Ctrl+0 for fit. Zoomed pictures scroll in both directions; only the visible part is drawn.
- **Font** for text: a list in the toolbar, shown for the Text tool or a selected text, with the families installed in Windows (read by the app; nothing is downloaded). The default (Segoe UI, semibold) comes first, then fonts with Thai letters, then the others; symbol fonts and `@` variants are left out. Heavier or narrower faces that Windows files under a family, such as Arial Black, are not listed separately. A family that the app cannot draw by its listed name (Windows can list "Gill Sans" when only its ultra bold faces are installed) is left out. Other fonts are drawn in regular weight. Letters a font does not have, such as Thai, come from Segoe UI or Leelawadee UI, on the screen and in the file. The choice is remembered; a font that is gone falls back to the default.
- **Save** (Ctrl+S) writes a new file into the pictures folder, named by your file name format with ` (edited)`; nothing is overwritten and the picture as captured stays. **Save as…** asks where to put a PNG, edited or not; Windows asks before replacing a file, and the new content is written beside it first, so a failure leaves the old file. **Copy** copies what you see.
- **Hide** covers an area with a solid colour; nothing of what was under it is in the saved or copied picture. **The picture as captured still contains it**, as does anything saved or copied before you hid it. SnipRecord says where the original is and does not delete it.
- **Edits are not dropped silently.** Close or Esc asks Save, Discard or Cancel (Esc first leaves the text or tool). A new capture or Quit saves unsaved edits as a new ` (edited)` file without asking; if that fails, they stay in the preview window and you are told. **At sign-out or shutdown, and if an installer or uninstaller ends the app, unsaved edits are lost.**
- **Nothing is copied unless you ask.** Automatic copy of every picture can be turned on in Settings; it is kept out of the Windows cloud clipboard. A picture you copy with the Copy button is an ordinary clipboard item, so Windows may sync it if you turned that on. A picture over 50 million pixels, or one the clipboard refuses, is saved and the app says it was not copied.
- **History** (see [History](#history)): earlier pictures and videos as a grid of thumbnails beside a large view of the chosen one, to edit, copy, play, find or delete.
- **Three colour modes**, chosen in Settings, Appearance: **Light** (the default, also after an update), **Grey** (dark text on medium grey) and **Dark** (light text on dark grey). A click applies at once to every window of SnipRecord; unsaved edits and a running recording are not touched. The title bars are dark in Dark only. SnipRecord does not follow the Windows theme; the dialogs and the tray menu of Windows do. The tray icon, the drawing colours of the editor and what you capture, copy or save are the same in every mode.
- **Tray icon** with Open, the capture modes, Start/Stop recording, History, Settings and Quit. While recording, the icon has a red badge in a white ring (with a white centre if the microphone is on; grey while paused) and the tooltip says the same. Windows may keep the icon in its overflow list until you drag it onto the taskbar.
- **MP4 recording** of the whole desktop (all monitors) at up to 30 FPS, using an FFmpeg that you install. With exactly one display that is not rotated, FFmpeg captures with `ddagrab` (Desktop Duplication); otherwise, and if `ddagrab` does not start, with the slower `gdigrab`.
- **System audio** (on by default) and **microphone** (off every time the app starts) in the recording, each with its own switch. With both on, they are mixed into one AAC track. The microphone is opened only while you record with its switch on. Microphone recording was tested with the built-in microphone of one laptop, in recordings of a few seconds.

While the window is minimised, behind other windows or in the tray, success and failure are announced with a Windows notification without picture content (for a picture shown in the preview window, only failures). Do not disturb in Windows hides such notifications.

Captures are saved automatically as PNG files, by default in `Pictures\SnipRecord\captures`. Recordings go by default to `Pictures\SnipRecord\recordings`.

## History

The clock button in the header, or **History** in the tray menu, lists the pictures and videos in your save folders, newest first (by the time the file was last changed), with a filter for pictures or videos. On the left is a grid of thumbnails with name and date; on the right the chosen file, large, with its name, date, size in pixels and file size. The newest is chosen when the page opens. **Previous** and **Next** beside the large view move on.

**Which files are listed:** those directly in the chosen pictures and videos folders and in the default ones, not in subfolders. There is no database: the folders are read when the page opens, on **Refresh**, when the window gets the focus and after a recording is saved.

- Pictures: every `.png` file, also one that SnipRecord did not make, because a picture saved under your own name should not disappear from the list.
- Videos: only `.mp4` files with a name SnipRecord gives (any of the four name formats, with or without ` (2)`), because a videos folder often holds other videos. This includes the `.video.mp4` parts left by a recording that was not finished. A video you renamed is not listed.
- Not listed: links and junctions, the files of a recording that is running, and `.m4a` files.

**For a picture:** **Edit** opens it in the preview window with the editor open (disabled for pictures too large to edit). A double click, or Enter, opens it in the preview window without the editor, as after a capture (also with the preview turned off in Settings). **Copy**, **Show in folder** and **Delete** are under the large view. **For a video:** a still picture with a Play button; **Play** opens the Windows default player, and there are **Show in folder** and **Delete**. Editing an earlier picture and saving writes a new ` (edited)` file. Edits saved before are part of that picture; they can no longer be selected or changed. If the preview has unsaved edits of another picture, they are saved first, as before a new capture. After **Delete**, the next file is chosen.

**Delete** asks first, names the file, and moves it to the Windows Recycle Bin. If Windows cannot put it there (tried with a network share), it is not deleted and the app says why.

**When Windows does not answer:** another program can keep Windows waiting for a file. The page then says what it is doing ("Deleting …"), and the rest of it goes on working. After about 10 seconds it says that Windows has not answered and that the file may be open in another program; the result appears when the answer comes, also if the page was closed meanwhile. A waiting **Delete** can be cancelled with **Cancel deletion** as long as Windows has not started it; otherwise it goes ahead when Windows answers. A second Delete of the same file is not started. A late Open does not replace a picture shown since, and a late Copy does not replace what you copied since. Quit works while something waits, and a deletion that was still waiting then did not happen (tried with a test program that held the file).

Keyboard: the arrow keys, Page Up/Down, Home and End move through the grid and the large view follows, Tab goes on to the buttons, Enter opens or plays, Delete asks.

Nothing about the history is written to disk by SnipRecord. Thumbnails are made by Windows for the rows you see, with the request not to keep them in the Windows thumbnail cache, and are dropped when the page closes. The large view is made in memory to fit its pane; a very tall picture is shown whole and therefore narrow.

## Settings

The gear button opens the settings page. Settings are kept in `settings.json` in `%APPDATA%\com.tanagun.windows-snipping-recorder`. If that file is damaged, the defaults are used, a notice says so and the damaged file is kept under another name.

### Capture, recording and tray

| Setting | Default |
|---|---|
| Show a preview after a capture | On |
| Copy pictures automatically | Off |
| Pause recording while the PC is locked | On |
| Keep running in the tray when the window is closed | On (the first time, a notification says so) |
| Start with Windows (starts in the tray) | Off |
| File names | `SnipRecord 2026-12-25 21.04.33.png` |

**Updating from 0.2.0-beta.5 or earlier:** a value already in `settings.json` is kept. SnipRecord writes all settings whenever it saves any, so if that file exists, automatic copy is probably on in it; turn it off on the settings page.

File names use the local date and time. The other formats are `2026-12-25 21-04-33`, `SnipRecord_20261225_210433` and the names of earlier versions (`snip-<number>`, `recording-<number>`). A second file of the same second gets ` (2)`. Existing files are not renamed.

**Start with Windows** writes one value, `SnipRecord`, to the Run key of the current user and shows off if Windows has disabled it in its Startup apps list. Turning it off removes the value. The microphone is off at every start. Only one SnipRecord runs per Windows session; starting it again shows the running one.

### Save folders

Pictures (screenshots) and videos (screen recordings) each have a folder, at the top of the settings page, with **Change**, **Open folder** and **Use default**. In the main window, **Change folder** beside the path of the last picture or video opens the settings there. A folder is accepted only if SnipRecord can create and remove a file in it. New files go directly into it; files already saved are not moved. A change during a recording applies to the next one.

If a chosen folder is not available (for example a removed USB stick), a capture or recording does not start and the app says why. If a finished picture cannot be written there, it is saved in the default folder and a notice says so.

### Keyboard shortcuts

Shortcuts work system-wide, **only while SnipRecord is running**, also when it is minimised or in the tray.

| Action | Default |
|---|---|
| Choose a mode (capture menu) | Print Screen |
| Region | Ctrl+Alt+1 |
| Active window | Ctrl+Alt+2 |
| Full screen | Ctrl+Alt+3 |
| Scrolling | Ctrl+Alt+4 |
| Start / stop recording | Ctrl+Alt+5 |

Each can be changed, cleared or reset. A combination needs Ctrl, Alt or Win; function keys and Print Screen also work alone, F12 does not. A shortcut does what the button does, with the same delay and sound switches. **Active window** captures the window in front without the list; if SnipRecord itself is in front, it takes the next window behind it. During a capture or while a recording starts or saves, shortcuts are ignored. While recording, the window title and taskbar show it. A capture leaves the window as it was: minimised stays minimised.

**Print Screen:** while SnipRecord has this key, pressing it no longer copies the screen by itself; it opens the capture menu. Windows 11 may give the key to Snipping Tool even though SnipRecord registered it. SnipRecord reads (never changes) the Windows setting and, if it is not off, says so once and on the settings page. To turn it off: Windows Settings, Accessibility, Keyboard, "Use the Print screen key to open screen capture". Other programs, such as OneDrive, can also hold the key. Opening the menu with plain Print Screen has not been seen working yet: on one PC Snagit held the key, on another Snipping Tool answered it. If it does not work, choose another shortcut in Settings; Ctrl+Alt+S was tested by hand on a laptop. On some laptops Print Screen is on a function key (F9 on a ThinkPad T14 Gen 5, according to its manual).

## Recording and the lock screen

With the pause setting on, locking the PC closes the audio devices and stops the picture; after you sign in, recording goes on by itself. The pauses are not in the file and the timer does not count them. About the last second before the lock is cut off as well, because Windows reports a lock slightly after it happens, and recording starts again about two seconds after you unlock, so that the lock screen has time to fade out. There is no time limit for a lock. **Tested with two real locks of about 19 seconds on one laptop (one display, system audio, no microphone) and with simulated lock notifications.** An earlier build, without the wait after unlocking, let one odd frame through on another PC; the wait has not been tried on that PC. If Windows does not report locking, recording goes on and the app says so once. With the setting off, recording continues through a lock as before.

## Not implemented

- Editing in the main window's panel. Changing edits that were saved earlier. Layers and stickers.
- In the editor: selecting several things at once, rotating, changing which lies on top, resizing pen and highlighter strokes by handles, and selecting a crop (undo it instead). Bold or italic text.
- In the history: search, tags, renaming, playing videos inside the app, deleting several files at once and automatic clean-up.
- Recording a single region or window.
- Choosing a monitor.

## Limitations

- On one laptop, Ctrl+Print Screen did not open the capture menu when it was chosen as its shortcut, while F9 and Ctrl+Alt+S did. The cause is not known.
- The Grey and Dark modes were tried on one PC at 100%, and not on a display at 150%. Windows was set to its light theme; a PC set to dark, or to a high-contrast theme, was not tried.
- Colour modes: contrast is checked by script, and nobody has judged Grey or Dark by eye in real use. Greyed-out (disabled) controls are fainter than the limits used for the rest. After a change while SnipRecord is running, small things that the WebView draws itself, such as hover tooltips, may keep the earlier light or dark look until the next start; this was not checked.
- History, measured on one test PC with 2,000 small test files (five of them pictures up to 30,000 px): the list appeared in 0.3 s and the first thumbnails within 5 s; one thumbnail of a huge picture took up to 0.8 s; the app's processes used about 180 MB before, up to 330 MB with the page and about 250 MB some seconds after closing it (private memory). Slow or network folders were not measured. A damaged file shows a placeholder, and so does one marked as not on this PC (cloud storage; simulated with the file attribute only).
- A transparent PNG made by another program can be opened from the history, but saving edits of it fails ("came out incomplete"); discard the edits to leave it.
- **Edit** is disabled for pictures over 50 million pixels, or with a side over 32,767 pixels; they can still be saved elsewhere with **Save as…**. Editing a large picture takes much memory: on one test PC the app's processes together peaked at about 0.9 GB for 1000 x 30,000 pixels and about 1.7 GB for 1600 x 30,000 and 7000 x 7000 (private memory, including what earlier pictures of the same run had not yet given back). Saving took up to 1.3 s and copying up to 1.9 s. A PC with little memory was not tried.
- At fit, a picture wider than the window is shown smaller while editing; zoom in for fine work. You move around a zoomed picture with the wheel and the scrollbars, not by dragging. In the smallest window the tools take two rows and a zoomed picture has little room.
- No capture starts while the **Save as** window is open; the app says so. The window and its questions are excluded from screen capture a few milliseconds after they appear. Small windows that Windows or WebView2 open on top of them, such as hover tooltips and menus, may still show in a recording; this was not tested.
- Editing was tested with synthetic mouse, key and text input; by hand it was used once (see Status), which did not include selecting, zoom or the font list. The IME was simulated through the browser's debugging interface; no real Thai or other IME was used. In the automated tests 150% was emulated or forced in the WebView, not a scaled display. The open font list is drawn by the WebView in a window of its own; choosing in it was tested with synthetic keys only. Fonts were tried as installed on one PC.
- The preview window is hidden before every picture and is excluded from screen capture, so it is not in pictures or recordings (checked in a screen recording on a PC with one display). Windows decides whether it gets the keyboard focus; if not, click it. It opens on the primary display. At 150% its layout was only simulated in the WebView.
- The capture bar is hidden before every picture and is excluded from screen capture, so it is not in recordings. Windows notifications can be: whatever is announced while recording (for example that a picture was saved, or an error with a folder path) is in the video, and so is "Recording started", shown in the first seconds when the window is minimised or in the tray.
- A shortcut that another program or Windows already holds cannot be used; SnipRecord says so and marks it in Settings. Programs that run as administrator, and games that read the keyboard directly, may keep shortcuts from arriving; this was not tested.
- Shortcut names follow the US layout's key positions. Apart from Ctrl+Alt+S, only synthetic key presses were used in tests; keyboard layouts other than the test PC's were not tried. On layouts with AltGr, a Ctrl+Alt shortcut can collide with typing a character.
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
- With `ddagrab`, a change of display mode interrupts the picture, and so does the lock screen if the pause setting is off; according to Windows a UAC prompt and Ctrl+Alt+Del do too. SnipRecord keeps recording sound, holds the picture still and goes on when the screen can be captured again. If the desktop stays away for 5 minutes, or the screen size or rotation changes, the recording ends and what was recorded is saved. If you press Stop or quit the app before the desktop is back, or the recording ends during the gap, the file ends where the picture was lost, without the sound recorded after that. A display mode reset was tested on one PC, and locking and signing in again once on a laptop; the UAC prompt and Ctrl+Alt+Del were not.
- With **Pause recording while the PC is locked** off, a recording goes on while locked and frames are recorded; assume the lock screen can be in the video.
- Different screen frames per second in the file, measured on one test PC (1280x1024) with a 60 FPS clip playing: about 22 to 24 with `gdigrab` and 27 to 30 with `ddagrab`. On a laptop (1920x1200) the app recorded about 21 to 23 with `gdigrab` and 30 with `ddagrab`, and on a desktop PC (2560x1440) 30 with `ddagrab`.
- With `ddagrab` the sound runs slightly ahead of the picture: on average about 0.06 s on the test PC and 0.04 s on the laptop. In eight 290 s recordings of the final version on the test PC, two had a moment beyond 0.1 s (0.11 s and 0.42 s). In later runs the whole PC stalled for about half a second at times, which a second recorder saw too; whether that caused the 0.42 s is not known.
- Sound comes from the Windows default devices at the moment recording starts. If you switch to another device during a recording, the app does not follow it. If the device is disconnected, the video continues and the rest of that source is silent, with a warning.
- Sound is added after you press Stop, so long recordings take longer to save. Quitting while recording saves first, and the process stays until that is done. At sign-out or shutdown SnipRecord asks Windows to wait and brings its window up; Windows or you can still end it before a long recording is saved. This was tested only by sending the window messages, not by signing out.
- During a recording, the video is in `<name>.video.mp4` (after an interruption or a lock also `.video-2.mp4` and so on, joined when you press Stop) and any raw audio is in the app cache folder (about 1.4 GB per hour per source). Saving needs free disk space for a second copy of the video, and after a pause also for a second copy of the raw audio. If adding the sound fails, you keep the video without sound.
- If FFmpeg stops by itself (for example it crashes or the disk is full), the recording ends and the app says what was saved. The last few seconds are lost. A recording that is only a few seconds old may have no usable video; then only the sound is saved, as `.m4a`. If SnipRecord itself crashes, the `.video.mp4` files are left behind and can usually be played.
- DRM or otherwise protected content is not specially detected. It can come out black, without an error message.
- The uninstaller removes the Run value of **Start with Windows**; a Startup apps on/off note that Windows itself keeps may remain (from reading the installer script, not tested). With the app left in the tray, an installer or uninstaller finds it running and ends it (after asking, unless run silently), which does not save a recording: use Quit first. If SnipRecord is ended by force, its FFmpeg is ended with it, so the screen is no longer recorded; the unfinished `.video.mp4` stays behind, without sound.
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

`npm run test` builds and also runs the tests of the editor's rules (`tests/`), which need Node.js 22.18 or newer; CI does not run them.

## Releases

Pushing a `v*` tag runs the release workflow. The tag must match the version in `package.json`, `tauri.conf.json` and `Cargo.toml`. The workflow publishes the installer and `SHA256SUMS.txt`. Tags containing `-` are marked as pre-releases.

To check a download in PowerShell, compare the output of `Get-FileHash <installer>` with the value in `SHA256SUMS.txt`.

## Roadmap

1. Test microphone recording with more devices and longer recordings.
2. v1.0.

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
