# Architecture

Snapter is a screenshot app for Windows and macOS with a simple editor, and it records videos. One Rust process captures and records the screen, lets the user pick an area, and owns the files; a page in the system's web view (WebView2, or WebKit on a Mac) is the editor. Where nothing else is said, this document describes Windows; *Two systems* says what is different on a Mac. This document explains how the pieces fit together, the main flows, and why some less obvious choices were made. For features, see [README.md](README.md). The structure follows Stickyboard, its sibling app.

## Goals that shape the design

| Goal | Consequence |
| --- | --- |
| **Fast from the key press** | Capturing and picking are the system's own functions, called from Rust (Win32 and GDI on Windows); no page is involved until there is something to edit. The app stays in the tray with its window loaded, so the editor only has to draw. Pixels reach it from memory, before any file is written. |
| **Simple** | One key for areas, windows and screens. One window, one row of tools, one panel. |
| **Never lose a capture or an edit** | The captured image is written once and never changed. Edits are saved apart from it, in order, and retried on failure. Quitting waits for both. What gets deleted, by the user or because it is old, goes to the Recycle Bin, or the Trash on a Mac. |
| **100% local and private** | The network is used for one thing, the question about new versions, which says nothing about the user and can be turned off. A strict CSP, and all data in one folder under the user profile. AI agents get nothing until the user allows it, and then only finished pictures. |

## Overview

```text
┌───────────────────────────────────── snapter.exe ──────────────────────────────────────┐
│                                                                                        │
│  Rust core (src-tauri/src)                        Webview page (index.html + src/*.ts) │
│  ┌──────────────────────────────┐   invoke()      ┌──────────────────────────────────┐ │
│  │ commands.rs ◄────────────────┼─────────────────┤ api.ts ◄── app.ts ── saver.ts    │ │
│  │                              │   events        │              │                   │ │
│  │ capture/  overlay, screens   ├────────────────►│ editor.ts ── render.ts, model.ts │ │
│  │ record/   bar, video, sound  │                 │ player.ts ── cuts.ts             │ │
│  │ platform/ one per system     │   capture://    │ filmstrip.ts, settings.ts        │ │
│  │ library.rs, config.rs        ├────────────────►│ previews (<img>), <video>        │ │
│  │ shortcuts.rs, tray.rs        │                 └──────────────────────────────────┘ │
│  └──────────────────────────────┘                                                      │
└────────────────────────────────────────────────────────────────────────────────────────┘
```

The installer puts a second, small program beside it: `snapter-cli.exe`, for AI agents. On a Mac, it is in the app, too (`Snapter.app/Contents/MacOS/`). It asks the running app through a named pipe or a socket (see *Answering an AI agent*).

A second launch is caught by `tauri-plugin-single-instance`: it hands its arguments to the running app and exits. That is also how `snapter --capture` reaches the app.

## Backend modules (`src-tauri/src`)

| Module | Responsibility |
| --- | --- |
| `lib.rs` | Entry point: parses the CLI, builds Tauri (plugins, commands, window events, the scheme for previews and videos, the navigation guard) and owns `AppState`. On exit it waits up to 10 s for writes in progress (`Writes`). |
| `capture/mod.rs` | One capture from start to end, on a thread of its own: hide the window, freeze the screens, pick, hand the pixels to the editor, then encode, copy and store. |
| `capture/select.rs` | What the pointer means while picking: window under it, drag, screen. Pure, with tests. |
| `capture/look.rs` | What the overlay shows and where: the lit target, the magnifier, the hint. The same on both systems. Pure, with tests. |
| `record/mod.rs` | One recording from start to end: pick, the bar, the recorder, and what becomes of it. `Session` holds what the buttons do, apart from the windows, so it can be tested. |
| `record/bar.rs` | What is on the bar, where, and what a click or a key on it does. Its windows are in `platform/`. |
| `record/recorder.rs` | The loop that writes 30 pictures a second, and the sound. |
| `record/sound.rs` | What the computer plays and the microphone, put in place by the time it was heard, and mixed. |
| `record/video.rs`, `record/nv12.rs` | Which part of the screens is recorded, and how large the video is; the pictures in the format that encoders take. |
| `record/clock.rs`, `record/export.rs` | The time without the pauses; a recording without what was cut out, as a new file. |
| `platform/` | What is different on each system, under the same names: `windows/` and `macos/`. The rest of the app uses `platform::…`. See *Two systems*. |
| `platform/windows/record/` | The bar, the frame around the area and the countdown as plain Win32 windows (`bar.rs`); the pictures from desktop duplication, or GDI where that doesn't work (`frames.rs`); the sound devices with WASAPI (`sound.rs`); MP4 files with Media Foundation (`media.rs`). |
| `platform/macos/record/` | The same with AppKit panels (`bar.rs`), ScreenCaptureKit (`stream.rs`, `frames.rs`, `sound.rs`) and AVFoundation (`sound.rs` for the microphone, `media.rs`). |
| `platform/…/screen.rs` | `Snapshot`: a picture of the screens (one GDI `BitBlt`), the monitors and their scaling, and the open windows with their titles. |
| `platform/…/overlay.rs` | The full-screen window that shows the frozen picture and what `look.rs` says. |
| `platform/…/clipboard.rs` | Puts an image on the clipboard as `PNG` (exact, with transparency) and `CF_DIB` (for older programs), or a recording as a file (`CF_HDROP`). Also has the system's count of changes, which tells whether something else was copied since. |
| `platform/…/recycle.rs` | Moves a folder to the Recycle Bin. Windows asks it before it deletes something, and it refuses what would be deleted for good. |
| `platform/…/save_dialog.rs`, `platform/…/shortcuts.rs` | The system's *Save as* dialog; the default shortcuts, and who else uses Print Screen. |
| `platform/…/web.rs` | Asks a web server for something small: WinHTTP, or `NSURLSession` on a Mac. Both use the system's proxy and certificates. Also has how the name of an installer for the system ends. |
| `platform/windows/paint.rs` | Drawing with GDI, shared by the overlay and the bar. |
| `pixels.rs` | An RGBA image: PNG and JPEG encoding, the clipboard bitmap (`CF_DIB`) and previews. |
| `library.rs` | The captures on disk, one folder each. Ids come from the page, so anything that isn't exactly an id is refused. |
| `save_dialog.rs` | File names made from window titles, for the *Save as* dialog. |
| `commands.rs` | The IPC surface. Thin; anything that encodes, reads or writes runs on a blocking thread. |
| `config.rs` | `config.json`: settings, tool styles, window placement, last area. Tolerant of unknown and missing keys; written atomically. |
| `shortcuts.rs` | System-wide shortcuts, stored as text such as `Ctrl+PrintScreen`. Picks free ones on the first start and reports the ones another app uses. |
| `tray.rs` | Tray icon and menu, and the graceful quit request. |
| `update.rs` | Looks for a new version on GitHub, once a day. The only code that uses the network. |
| `agent/server.rs` | Answers `snapter-cli`: checks that the user allows it, lists captures, has the page draw one, or has the user pick. |
| `agent/program.rs` | `snapter-cli` itself (`src/bin/snapter-cli.rs`): arguments, help, exit codes, starting the app, and writing the PNG file. |
| `agent/mod.rs` | The messages between the two. |
| `platform/…/agent/` | How they reach each other: the named pipe or the socket that the messages go through (`pipe.rs`), and starting the app (`mod.rs`). Also puts the program's folder on the user's PATH, and takes it off again (`user_path.rs`). |
| `platform/macos/quit.rs` | Has macOS wait until everything is saved, when it wants the app to quit. |
| `cli.rs`, `paths.rs`, `logs.rs`, `window_state.rs`, `error.rs` | Arguments; the data folder and atomic writes; one log per day, kept for 14 days; window placement and theme; `AppError`. |

## Frontend modules (`src`)

| Module | Responsibility |
| --- | --- |
| `app.ts` | Ties the window together: toolbar, panel, captures, keyboard, opening and quitting. |
| `editor.ts` | The canvas: turns the pointer and keys into edits. Knows nothing about files or the rest of the window. |
| `render.ts` | Draws a capture with its edits. The editor, the copied or saved picture and the previews all use it, so they are the same. |
| `model.ts` | The document (`Doc`: items and crop) and its geometry: bounds, hit tests, handles, moving and resizing. Pure. |
| `tools.ts` | The tools, their keys, and the style each was last used with. |
| `player.ts` | The open recording: playing, the timeline, and selecting what to cut out. Plays it as it will be saved. |
| `cuts.ts` | What is cut out of a recording, and what is left. Pure. |
| `history.ts` | Undo and redo: a list of documents that share what didn't change. Quick changes of the same kind (dragging a slider) are one step. |
| `saver.ts` | Saves edits a moment after they are made, one capture at a time, and retries. |
| `view.ts` | Zoom and position of the picture. |
| `filmstrip.ts` | The captures on the left or along the bottom (`capturesPosition` in the settings), which can be hidden (`showCaptures`), and *All captures*. Loads 60 at a time. The page is the same for both places; only the styles differ (`.captures-left`). |
| `settings.ts`, `shortcuts.ts`, `ui.ts`, `time.ts`, `icons.ts` | The Settings dialog; reading a key press, into a shortcut or as one of the app's own keys on any keyboard; messages; dates; icons. |
| `platform.ts` | What is different on a Mac: Command for Ctrl, a few words, and hiding what is only about Windows (`.windows-only`). |
| `api.ts`, `types.ts` | One typed function per command, and the types shared with Rust. |

`*.test.ts` files test the module next to them. The ones that need a page start with `// @vitest-environment happy-dom` and load the real `index.html` through `test-page.ts`.

## Two systems

`platform/mod.rs` lists what each system has to provide, and picks `windows/` or `macos/` when the app is compiled. Everything else is shared: what the pointer means while picking (`select.rs`), what the overlay shows (`look.rs`), the library, the settings, what AI agents can ask for and the page.

What is different on a Mac:

- **Pictures** come from ScreenCaptureKit (`SCScreenshotManager`), one for each screen, which needs macOS 14. The user has to allow it once (*Screen & System Audio Recording*), and the app has to start again after that. Until then a capture fails with `ScreenNotAllowed`, and the window shows with the message.
- **Coordinates.** macOS measures in points, and a point has two pixels on one screen and one on another, so there are no physical pixels that fit all of them. `capture/` gets the pixels of the sharpest screen instead (`Snapshot::unit` for a point). A cut from a single screen has that screen's real pixels again.
- **The overlay** is a panel for each screen, because a window can't be on two. The panels don't make Snapter the active app. What is on them are layers that the graphics card puts together, so there is no partial redraw. All of it runs on the main thread, and `select` waits for it on the thread of the capture.
- **A recording** gets its pictures from a stream of ScreenCaptureKit (`SCStream`), which already has them in the size and format of the video, and sends one when something changes. It is for one screen, so an area across two has two streams, and `Picture::put_together` makes one picture of theirs. For an area on one screen, nearly always, the pictures go to the encoder untouched. `AVAssetWriter` makes the file. It is told that the pictures come in real time, also for an export: otherwise it waits for the sound before it takes more pictures, and both come from one thread. Like the screenshots, the pictures are sRGB, and the file says so.
- **The recording bar** is made of panels like the overlay's, and the frame around the area has one for each screen. macOS 15 and later no longer keep a window out of pictures because it asks for that. So the bar says which windows are its own (`screen.rs` → `leave_out`), and every picture and every stream is asked for without them. The panels are on the main thread and `Session` is on the thread of the recording, which never waits for the main thread: on quitting, that one waits for the recording.
- **The sound** the computer plays is a second stream of ScreenCaptureKit. The microphone is AVFoundation's (`AVCaptureSession`), because the stream has none before macOS 15. macOS asks the user for the microphone when it is turned on the first time. For that, the app needs the text in `Info.plist` and the right in `Entitlements.plist`; without the text, macOS would end the app, so it doesn't ask then.
- **Stopping from the menu bar.** macOS shows there that the screen is recorded, and lets the user stop it. That counts as *Stop* on the bar (`Screen::is_stopped`).
- **The clipboard** gets the image as PNG, marked for this Mac only: Universal Clipboard would hand it to other devices.
- **Deleting** goes to the Trash. **The tray** is an icon in the menu bar, and a click opens its menu. A capture from there waits a moment (`MENU_FADE`), or the menu would be in it.
- **Quitting** from the app's menu, with Command+Q or from the icon in the menu bar goes through `tray::request_quit`. For *Quit* in the Dock, logging out and shutting down, AppKit asks the app's delegate (`applicationShouldTerminate`). That is Tauri's, which doesn't know the question, so `quit.rs` adds the method to it. It has AppKit wait, asks the page to save as always, and answers when the page is done. If the page can't quit yet, because something can't be saved or a file is still being made, the answer is no: the user sees why, and a log out is stopped.
- **The hidden window.** WebKit suspends a page that hasn't been seen for some minutes, and then no agent would get a picture. `backgroundThrottling` in `tauri.conf.json` turns that off. When the app starts without its window, it doesn't become the active one (`start_quietly`): the keyboard would go nowhere.
- **AI agents** reach the app through a socket in the folder that macOS keeps for the user's caches (`/var/folders/…/C/`). It isn't in the data folder, because the Finder can't copy a socket, and people copy that folder to back it up. The file stays when the app crashes, so a lock beside it tells whether an app is there. `snapter-cli` has macOS open the app (`/usr/bin/open`) rather than starting it itself. Otherwise macOS would take the app for a part of the terminal, which would then need the permission to see the screen. The PATH is a line in `~/.zprofile`, and only for an app in *Applications*.
- **The installer** is a `.dmg` for Apple chips (`tauri.macos.conf.json`). It has no signature that Apple knows, so macOS refuses the first start until the user allows it, and may ask for the screen again after an update.

## Key flows

### Taking a capture

1. A shortcut, the tray, the command line or the *Capture* button calls `capture::start`. Only one capture runs at a time. If it came from the app's own window, that window hides first; with a shortcut it stays, because it may be what the user wants to capture. A capture with a delay waits first; a new request meanwhile takes its place.
2. `Snapshot::take` copies the screens. This is the slowest step (about 10 ms per million pixels, spent inside Windows), so *whole screen* and *same area again* copy only what they need.
3. For an area, `overlay::select` shows the picture, dimmed, in a window over all screens. The user picks on a still picture: menus and tooltips stay, and nothing moves meanwhile. Each mouse move redraws only the parts that changed, off screen first, so nothing flickers. What is lit before and after isn't one of them, so a large area is as quick to drag as a small one.
4. The selected pixels go into `AppState::newest`, and `capture:new` tells the page. The page asks for them (`load_image`), draws, and then has the window shown (`show_window`), so the capture before it never flashes by. If the page is too slow, the window shows after 1.5 s anyway.
5. Meanwhile the capture thread encodes the PNG, puts it on the clipboard, and writes `image.png` and `thumb.png`. `capture:stored` then tells the page, which loads the preview or shows what went wrong. Once `image.png` is there and the page has the pixels, `newest` lets go of them: the app is in the tray most of the time.

On Windows, all coordinates in `capture/` are physical pixels on the virtual desktop: the thread is per-monitor DPI aware, so screens with different scaling just work. They can be negative.

### Recording a video

1. The shortcut, the tray, `--record` or the *Record* button calls `record::toggle`. While there is a recording, the same call goes one step on instead: it starts, or it stops. `record` runs on a thread of its own, which owns the windows of the bar on Windows.
2. The area is picked with the same overlay as a capture. It gets even sides, because the colors of a video have half its resolution, and it stays where it is on the screen: a window that moves away isn't followed.
3. The bar shows. *Record* starts the recorder (another thread) and the countdown at once, so that the encoder and the sound devices are open when the countdown ends. `Session` tells the recorder what the user wants through `Line`, and the recorder looks at it for every picture.
4. The recorder writes a picture for every thirtieth of a second. On Windows, desktop duplication only reports what changed; if nothing did, the same picture is written again, which costs almost nothing. It is made for a single, upright monitor, so for other areas GDI copies the screen. If the encoder can't keep up, pictures are left out: the time stays right.
5. Sound comes in packets that Windows stamps with the time. It is mixed a quarter of a second later, when all of it is there, and goes to its place by that stamp, so it can't drift away from the picture. What the computer plays is moved 40 ms back: Windows hands it over before the speakers play it, and a picture on the screen is a moment old. macOS gets the same 40 ms. During a pause, the clock (`Clock`) stands still and what is heard is left out. Sleep counts as a pause, too: the clock of Windows goes on meanwhile, so the recorder notices that it didn't run for a while (`leave_out_sleep`). The clock of macOS stands still.
6. When it stops, the file is completed, and `thumb.png`, `info.json` and `image.png` (the first picture) are written. `image.png` comes last, because with it the recording is listed. Then it opens in the page like a capture (`capture:new`), and its file goes on the clipboard if the settings say so.

A recording isn't lost when the app quits, Windows shuts down or the disk is nearly full: the file is completed first (`Writes`, `Session::end_now`). Only a crash or a power cut leaves a file that can't be played; its folder has no `image.png`, so it isn't listed.

On Windows, the MP4 is written by Media Foundation, which is part of it, with the encoder of the graphics card if it has one, or else Windows' own. Both are told not to build pictures on later ones: Windows' own would then start every video a picture late. Its libraries are loaded when they are needed (`media.rs` → `Api`): an N edition of Windows doesn't have them, and Snapter wouldn't start there if it were linked to them.

The recorded file never changes. What is cut out is in `edits.json`, as `cuts` in milliseconds, and the page skips it while playing. *Copy* and *Save* send the parts to keep. Without cuts, that is the file itself. With cuts, `export.rs` decodes it and encodes the parts again, because a video can only be split without that every two seconds. The result is kept beside the recording as `… (cut).mp4`, since what is on the clipboard is only a path.

### Editing

The document is a list of items in the image's own pixels, plus a crop. Items are never changed in place. Each change makes a new `Doc`, goes into `History`, is drawn on the next frame, and is queued in `Saver`. Items are drawn in layers (`layerOf` in `model.ts`): pictures, blurs, solid blurs, and everything else. Blur is computed from the captured image with the pictures on it, not from what is drawn over them. It takes the place of what it hides rather than being drawn on top: where a picture is see-through, so is its blur. For the same reason, a solid blur (a black box, `fill` in the item) has a layer above the others: an overlapping blur would put the blurred image in the place of the black. The editor keeps the squares of each blur from frame to frame (`BlurCache`); finished pictures and previews always make them again.

`Saver` writes `edits.json` and then a new preview. A failed save is retried until it works. *Copy* and *Save* draw the document at full size (`render.ts` → `flatten`) and send the raw pixels to Rust, which encodes them.

`Ctrl+C` always copies the finished picture, whatever is selected: what was just drawn is selected, and the picture is what other apps should get. `app.ts` keeps the selected items beside it (`copied`), with the clipboard's count of changes after the copy. `Ctrl+V` on the same capture asks for the count again (`clipboard_count`). If it is the same, nothing else was copied in any app, and the items are pasted; otherwise the picture on the clipboard is. On another capture it is always the picture, so that a finished one can go onto a canvas.

### Blank canvas

A canvas is a capture whose `image.png` is white, marked `canvas` in `info.json`; everything else works on it as usual. Pasting or dropping a picture while one is open calls `add_picture`, which keeps it as `picture-<n>.png` in the capture's folder, and adds a `picture` item with that name to the document. The pixels aren't in `edits.json`, which is written with every change. `app.ts` loads the files when the canvas is opened and hands them to the editor and `render.ts` together with the image (`Images`).

### Deleting old captures

Unless the user turned it off (`autoDelete`), captures taken more than 60 days ago (`MAX_AGE_DAYS` in `library.rs`) go to the Recycle Bin. `deleteOld` in `app.ts` looks for them after the start and every hour. Rust only says which ones are old enough (`old_captures`), because the page knows what is in use: the open capture and the one that is loading stay, and so does one with edits that aren't saved. Those the user keeps (`keep` in `info.json`) aren't among them, and the page looks once more before each, because one can be kept meanwhile. While something is copied or saved, nothing is deleted.

They go one at a time, oldest first, the same way as when the user deletes one (`recycle` in `app.ts`), and the setting is checked before each. If one can't be deleted, it comes back, the rest waits for the next hour, and that one isn't tried again until the next start: without a Recycle Bin, it would be the same for all of them. Turning the setting on deletes nothing right away, so a click by mistake can be undone. If `config.json` can't be read, the setting is off, unlike the other defaults: the user may have turned it off.

### Answering an AI agent

1. `snapter-cli` connects to the pipe, which is a socket on a Mac. If there is none, it starts the app with `--minimized`, but only if `config.json` allows agents. The app is started without inherited handles: an agent reads the program's output until every copy of that handle is closed, so it would otherwise wait until the app quits.
2. `agent/server.rs` answers each connection on a thread of its own, at most 16 at a time: a program that connects and says nothing keeps its thread waiting. It checks *Settings → AI agents* for every request, and once more before the answer goes out: until then, it may have waited for other requests, for the page or for the user (`while_allowed`). Pictures are drawn one after the other, however many are asked for at once.
3. For a capture, it emits `agent:draw`. The page draws it with `render.ts` → `flatten` and sends the pixels back (`drawn`), so an agent sees what *Copy* would give. This leaves the open capture, and what is being typed on it, alone. After a start it first waits until the page is ready. If some of the edits can't be read, the agent gets an error instead, also for the open capture: a blur may be missing. Which capture is open (`open`) only the page knows, so it says so with every change (`capture_opened`), the first time before it is ready.
4. For `pick`, it runs the overlay, with a hint that says who asks. The capture goes to the library, but not to the clipboard or the editor.
5. The picture is made to fit in 2000 × 2000 pixels, unless the full size was asked for, and goes back as PNG. `snapter-cli` writes the file.

The pipe's name comes from the data folder, so a test instance with its own `SNAPTER_HOME` has its own pipe. Requests and replies are one line of JSON each; the PNG follows its reply.

### Looking for a new version

1. The page calls `check_for_update` at the start and every hour (`checkForUpdate` in `app.ts`), unless the user turned that off (`checkUpdates`). `update.rs` checks the setting again, and asks GitHub only when a day has passed since its last answer. That time and the version it found are in `config.json` (`lastCheck`), so restarts don't ask again.
2. GitHub describes the latest published release as JSON. Only its tag and the names of its files are read. A release without an installer for this system doesn't count: some are for Windows only.
3. Without an answer, for example offline, the next hour tries again, and what was known before stays. An answer that can't be used counts for the day: asking again soon wouldn't change it.
4. If the version is newer than this one, *Settings* and its tab *About* get a dot. A message tells the user once per version. If the window is in the tray, that waits until it shows (`app:shown`).
5. *Download* opens a fixed address in the browser, never one from the answer. Snapter downloads and installs nothing itself: that would need signed updates.

As with deleting old captures, the setting is off if `config.json` can't be read.

### Close and quit

The window never really closes: it hides to the tray, or, with *Close to tray* off, asks to quit. Quitting goes through `tray::request_quit`. The page saves what is waiting, lets a copy or a *Save* in progress finish (`quitLater` in `app.ts`), and calls `quit_app`; if the page is stuck, the app quits after 3 s. `on_exit` then ends a recording in progress, and waits for captures and recordings that are still being written. When the window hides to the tray, `app:hidden` tells the page, so that no video plays on: a webview doesn't notice.

### Shortcuts

On the first start `choose_free` takes the first default that can be registered. Shortcuts are paused while Settings records a new one. *Print Screen* can be taken in two ways that registering doesn't reveal: Windows itself opens the Snipping Tool with it (read from the registry, shown in Settings with a link), and other screenshot apps may watch the keyboard directly.

## IPC

- **Images are raw bytes**, with their size in `x-width` and `x-height` headers. As JSON they would be several times larger. `load_image` answers with the width and height as two 32-bit numbers, then RGBA.
- **Previews** are ordinary images from the app's own scheme, `http://capture.localhost/<id>?v=<n>` (on a Mac `capture://localhost/…`), answered by `lib.rs` → `preview`. `v` changes when the preview does.
- **Recordings** come from `http://capture.localhost/video/<id>`, answered by `lib.rs` → `video` in parts of at most 4 MB, as the player asks for them (`Range`). Only the app's own page may read their pixels, for *Picture of this frame*.
- **Events** from Rust: `capture:new`, `capture:stored`, `recording:active`, `recording:failed`, `recording:progress` (while cutting), `settings:changed` (by the recording bar), `agent:draw`, `app:shown`, `app:hidden`, `app:quit-requested`.

## Data on disk

```text
%USERPROFILE%\.snapter\          (or SNAPTER_HOME; on a Mac ~/.snapter)
├── config.json      settings, tool styles, window, and the last look for a new version
├── library\<yyyymmdd-HHMMSS-mmm[-n]>\
│   ├── image.png    written once
│   ├── picture-<n>.png   pictures put on a canvas, written once
│   ├── Recording <id>.mp4         a recording, written once
│   ├── Recording <id> (cut).mp4   what was last copied or saved of it, if it has cuts
│   ├── info.json    id, time, size, window title, whether it is a canvas, length of a recording,
│   │                whether the user keeps it
│   ├── edits.json   {"version":1,"crop":…,"items":[…]}; the page's format. Rust only
│   │                looks whether there is a crop or an item (`is_edited`). For a
│   │                recording: {"version":1,"cuts":[{"from":…,"to":…}]}
│   └── thumb.png    at most 360 × 240
└── logs\snapter-YYYY-MM-DD.log
```

There is no database: the folders are the list, and their names sort by time. A folder without `image.png` (the app was stopped while writing it) isn't listed. Deleting moves the folder to the Recycle Bin, or fails where there is none: Windows would delete it for good without a word.

## Security model

- The page can call only the commands in `commands.rs`, plus listen to events (`capabilities/default.json`). It can't name files: captures are addressed by id, pictures on a canvas by a name that `is_picture` checks, and *Save* gets its path from the Windows dialog in Rust.
- The CSP allows only the app's own scripts, styles, previews and recordings (`media-src` names nothing but the app's own scheme). The navigation guard keeps the window on the app's own page.
- Images opened or pasted are decoded by the webview, in its sandbox. Rust decodes only its own `image.png` files, with a size limit, and passes a canvas's pictures on to the webview as they are.
- AI agents are let in by the user (`agentAccess`, off by default). They get the finished picture, never `image.png`, and window titles only when they ask for them. The pipe accepts only the same Windows user and no other computers, and `snapter-cli` checks that the pipe belongs to that user: another one could have made it first, and answer with anything. On a Mac, the socket is in a folder that only the user can open, and both ends ask macOS which user is at the other one. The app gets no file path from it: `snapter-cli` writes the file. This keeps an agent from getting more than the user expects; it can't keep out a program that reads the user's files itself.
- The question about new versions goes from Rust to `api.github.com` over HTTPS. It has the app's name in it, which GitHub requires, and no version, cookies or ids. The answer is limited to 1 MB, and only a valid version number out of it is ever shown. The page itself still can't reach the network.
- The microphone is off until the user turns it on, and the bar says so before every recording. Nothing is recorded before *Record* and the countdown, or during a pause. Agents can't start a recording or get one.
- What goes on the clipboard is marked as not to be uploaded (`CanUploadToCloudClipboard`), because Windows can sync the clipboard to other devices. The clipboard history is local and still gets it.
- Captures are not encrypted. They are as private as the user's Windows account. On a Mac, other users can look into a new folder, so the app closes `~/.snapter` to them at every start, and `snapter-cli` the folder for its pictures (`make_private`). A folder that the user made for `SNAPTER_HOME` keeps its permissions: they may share it.
- Blur averages the area into coarse squares, so the copied or saved picture no longer has the details. The library keeps the original on purpose, and the README says so.

## Testing

- **Rust** (`npm run test:rust`): selection rules, overlay drawing (partial redraws must equal a full one), pixel formats, library ids and listing, which captures are old, config, paths, window placement, shortcuts, CLI, what is kept when copying fails, when to look for a new version and what counts as one, what a web server is told (one on this computer, in the test), and for AI agents the access check, the arguments, the messages, the pipe and the PATH. Decisions are functions apart from the window or the app handle they are for, so they can be tested without one; `testing.rs` makes an `AppState` in a scratch folder, and compares what is sent to the page with the interfaces in `types.ts`: a struct that both have needs a line with `assert_page_knows` in a test. The messages of the overlay and the bar are tested on windows that are never shown. For recordings: the clock, the mixer, the conversion of pictures, what the buttons do, and a video that is really written, cut and read back. That last one is skipped where Windows has no encoders. The parts that both systems share are tested on both; the video is written, cut and read back with the encoders of each. Where the system lets the tests see the screen, a second of it is recorded, too. On a Mac: cutting out of pictures of two screens with different scaling, what keys and the pointer do on the overlay, what the magnifier shows, the frame of a recording across two screens and the pictures put together from both, without the screen itself; the line in `~/.zprofile`, with a real zsh in a scratch folder; that other users can't open a private folder; and that AppKit's question about quitting gets to `quit.rs`.
- **UI** (`npm test`): model geometry, undo, saving and retries, view, tools, shortcuts and dates, in plain Node; and the window itself (toolbar, canvas, player, captures, settings, messages) on a simulated page (happy-dom) with a canvas that only records what is drawn, and a video that only says what it was told. `api.test.ts` reads `commands.rs` and `lib.rs`: the page must ask for the commands that there are, with the arguments that they take.
- **By hand**, because no test covers it: taking a capture from the screen, recording it (that sound and picture fit together, and that the bar isn't in it), the overlay on several monitors, the clipboard in other programs, the tray, the *Save as* dialog, the Recycle Bin (`cargo test -- --ignored recycle`), what GitHub really answers (`cargo test -- --ignored github`), and `snapter-cli` with the app running and not running. On a Mac also: the questions for the screen and the microphone, the overlay and the recording bar over a program in full screen, that the keyboard goes back to that program, a recording across two screens, *Quit* in the Dock and logging out right after drawing something, and an agent that asks for a capture when the window has been closed for ten minutes.

GitHub runs both kinds of tests, the lints and the format check for every pull request and push to `main` (`.github/workflows/ci.yml`). Ubuntu lints and builds the Rust code for Windows, with MinGW-w64 (`x86_64-pc-windows-gnu`). The Rust tests call Windows itself, so they run on Windows. The job that lints and tests the same code for macOS on a Mac (`macos-latest`) is turned off for now, because of the limit on Mac runners. The Rust jobs run at the same time, all with the Cargo profile `ci`: `dev` with dependencies that are not optimized, which compiles much faster. `build.yml` builds the installer for Windows (with MSVC), by hand or for a version tag, and runs the jobs of `ci.yml` beside it. The one for macOS is turned off, too. For a tag, a draft release gets the installer if everything succeeded. Every push to `main` keeps the compiled dependencies of the checks for the next runs; those of the installer are only kept by a run by hand on `main`. `pages.yml` publishes the landing page, `docs/`, on GitHub Pages when it changes on `main`.

## Extending

- **A tool:** add its item type to `model.ts` (creation, bounds, hit test, handles), draw it in `render.ts`, list it in `tools.ts` with a free key, and give it an icon. Older `edits.json` files must still open; `version` changes only if they can't.
- **A setting:** field in `config.rs` → `Settings` (with its default) and in `types.ts`, a control in `index.html`, in the tab of the Settings that it belongs to, and a line in `settings.ts`. Apply it in `commands.rs` → `apply_settings` if it affects the OS.
- **A command:** function in `commands.rs`, registered in `lib.rs`, wrapped in `api.ts`.
- **A command-line option:** `cli.rs` (parser, help and tests) and the README.
- **Something for AI agents:** a `Request` in `agent/mod.rs`, its answer in `agent/server.rs`, and the command with its help and tests in `agent/program.rs`. The help is all an agent has to go by. An MCP server would be another front end for the same requests.
- **Another system:** a module in `platform/` with everything that `platform/mod.rs` lists. `lib.rs` refuses to compile elsewhere until it exists.
