<img alt="App Icon" src="./app-icon.svg" width="100px" />

# Snapter - Screenshots with a simple editor

A fast, 100% local screenshot app for Windows and macOS. Press a key, drag over what you want, and the capture is on your clipboard and open in an editor with arrows, text, callouts, shapes, step numbers, blur and crop. Or record it as a video, and cut out what doesn't belong.

![Snapter with a capture open: an arrow, a box, a callout, a highlight and blurred email addresses drawn on it](./docs/screenshot.png)

Built with **Rust + Tauri 2**. Capturing, recording, picking an area, the clipboard and the files are native Rust; the editor is a dependency-free TypeScript page.

It does the same on both systems. This page describes Windows; [On a Mac](#on-a-mac) says what is different there.

## Features

- **One key for everything you point at.** `Print Screen` freezes the screen, then:
  - drag to take an area. A magnifier shows the exact pixel, and the size is next to it;
  - click to take the window under the pointer, or the whole screen when you click the desktop;
  - press `Enter` to take the whole screen, use the arrow keys to move the pointer by one pixel (`Shift`: 10), and `Esc` to drop the drag or cancel.
- **The whole screen, or the same area again.** `Ctrl+Print Screen` takes the screen the pointer is on. `Shift+Print Screen` takes the same area as last time, for a series of steps. *In 3 seconds*, *5 seconds* or *10 seconds* in the *Capture* menu and the tray menu leaves you time to open a menu first. Press `Print Screen` to stop waiting and capture right away.
- **Copied right away.** Every capture goes to the clipboard, so you can paste it without touching the editor.
- **A simple editor.**

  | Tool | Key | |
  | --- | --- | --- |
  | Select | `V` | Move, resize and change what you drew |
  | Arrow | `A` | Drag toward what you want to point at |
  | Text | `T` | Click and type, with or without a background |
  | Callout | `C` | A text box that points at something |
  | Rectangle, ellipse, line | `R` `O` `L` | `Shift` for squares, circles and straight lines |
  | Pen, highlighter | `P` `H` | Draw freely, or mark text |
  | Step | `N` | 1, 2, 3… with every click. Delete one, and those after it move up |
  | Blur | `B` | Makes an area unreadable, or covers it with a black box: *Hide with → Solid* |
  | Crop | `X` | Drag the edges, then `Enter` |

  Arrows, lines, the outlines of rectangles and ellipses, the pen and the highlighter can be solid, dashed or dotted: choose a *Line style* in the panel. Every tool remembers its color, size and style. Undo and redo, duplicate, bring to front, nudge with the arrow keys, and zoom with `Ctrl+scroll`. To move, recolor, duplicate or delete several things together, drag a frame around them with *Select*, or add one after the other with `Shift+click`. While you are zoomed in, hold `Shift` for the frame, too. `Ctrl+A` selects everything you drew. `Ctrl+C` and `Ctrl+V` add a copy of what is selected to the same capture.
- **Nothing is final.** The capture itself is never changed: arrows can be moved, text rewritten and a crop undone, also weeks later.
- **Your captures stay at hand** in a column beside the picture, and all together under *All captures*. If you prefer them in a row along the bottom, choose *Settings → General → All captures panel → Bottom*. The arrow next to *All captures* hides them when you want more room for the picture. Edits are saved as you make them. Deleted captures go to the Recycle Bin. On a drive without one, such as a network drive, Snapter doesn't delete them.
- **Old captures clean up after themselves.** Captures and recordings older than 60 days go to the Recycle Bin, counted from when they were taken. Snapter looks for them when it starts and every hour. The one that is open stays. To keep a single one, point at its preview and click the bookmark. To keep them all, turn off *Settings → Your captures → Delete captures older than 60 days*.
- **Copy or save the result.** `Ctrl+C` copies the picture with everything on it, also when something is selected; `Ctrl+S` saves it as PNG or JPEG.
- **Record a video.** *Record*, next to *Capture*, or `Ctrl+Shift+Print Screen`. Pick an area, a window or the whole screen as for a capture, then:
  - choose on the bar what is in it besides the picture: the **sound** the computer plays, the **microphone** (off until you turn it on) and the mouse **pointer**. It remembers your choice. Press *Record*, and after 3, 2, 1 it starts;
  - *Pause* or *Stop* it on the bar, which never shows in the video. *Discard* moves it to the Recycle Bin. The shortcut stops it, too. Recording a window records its place on the screen, so leave the window where it is;
  - watch it in the window. Drag the two handles below the video, or press `I` and `O` while it plays, to select a part: *Cut out* leaves it out, *Keep only* leaves everything else out. You can cut as often as you like, undo it, or restore it all weeks later;
  - `Ctrl+C` copies the video as a file, to paste in a chat, a mail or a folder. `Ctrl+S` saves it as MP4 (H.264 and AAC, 30 frames per second), which plays everywhere. *Picture of this frame* makes a capture you can draw on.
- **Other pictures too.** Paste them (`Ctrl+V`), open files (`Ctrl+O`) or drop them on the window, also several at once.
- **A blank canvas** (`Ctrl+N`, or the button next to *Capture*) to put pictures together: 1920 × 1080, white. Paste or drop as many as you like. Each can be moved, resized by its corners, stacked, duplicated and given a shadow, and every tool draws on top of them. Crop it when you are done.
- **At home on your desktop.** Tray icon, optional *Start with Windows*, light and dark theme, several monitors with different scaling, and shortcuts you can change.
- **Ready for AI agents,** if you want: tell one to look at your screenshot, and it sees your arrows and notes. See [AI agents](#ai-agents).
- **Tells you about new versions.** Once a day, Snapter asks GitHub for the newest one. If there is one, it says so once, and *Settings* has a dot until you install it: *Settings → About → Download* opens the page with the installer. Nothing is downloaded or installed by itself. To turn it off, use *Settings → About → Check for new versions*.
- **Private.** Your captures stay on your computer: no uploads, no account, no telemetry. The only thing Snapter uses the network for is the question about new versions. It says nothing about you or your captures; as for any website, GitHub sees your IP address. With that turned off, Snapter never goes online. If Windows syncs your clipboard across your devices, it leaves out what Snapter copies.

## Install

Run `snapter_<version>_x64-setup.exe`. It installs for your user only, so no admin rights are needed, to `%LOCALAPPDATA%\Snapter\`. Snapter needs Windows 10 or 11 (x64). To update, [download the new version](https://github.com/tlephan/snapter/releases/latest) and install it over the old one; your captures stay where they are.

## On a Mac

Snapter needs macOS 14 or later and a Mac with an Apple chip. Open `snapter_<version>_aarch64.dmg` and drag Snapter to *Applications*. Three things have to be allowed once:

1. **The first start.** The app isn't registered with Apple, so macOS refuses to open it. Choose *Open Anyway* in *System Settings → Privacy & Security*.
2. **The first capture.** Allow Snapter in *System Settings → Privacy & Security → Screen & System Audio Recording*. Then quit it and open it again. macOS may want this again after an update.
3. **The microphone,** if you want it in a recording. macOS asks when you turn it on, on the recording bar. If you said no, change it in *System Settings → Privacy & Security → Microphone*.

| | Default |
| --- | --- |
| Capture an area or window | `Control+Shift+4` |
| Capture the whole screen | `Control+Shift+3` |
| Capture the same area again | `Control+Shift+2` |
| Start or stop a recording | `Control+Shift+5` |

If you had Snapter 0.9.0, the shortcut for recordings is still off: set it in *Settings → Shortcuts*.

Some versions come with an installer for Windows only. Snapter doesn't tell you about those.

While a recording runs, macOS shows in the menu bar that the screen is recorded, and you can stop it there, too.

In the window, `Command` takes the place of `Ctrl`. The tray icon is in the menu bar, and closing the window leaves Snapter running there. Deleted captures go to the Trash. Your captures are in `~/.snapter`, which only you can open.

**The command line** is the same. The program is `/Applications/Snapter.app/Contents/MacOS/snapter`. Open Snapter before you use it: if a terminal starts it, macOS asks for the permission to see the screen for the terminal.

**AI agents** work as [described below](#ai-agents), with three differences:

- *Let AI agents get your captures* puts `snapter-cli` on your PATH with a line in `~/.zprofile`, which zsh reads when you open a terminal. Turning it off takes the line out again, so do that before you delete Snapter. If you use another shell, or Snapter isn't in *Applications*, use the full path: `/Applications/Snapter.app/Contents/MacOS/snapter-cli`.
- Pictures go to `$TMPDIR/snapter` if there is no `--out`. Only you can open that folder.
- An agent in a sandbox may not be able to reach Snapter. Allow it to run `snapter-cli` outside of the sandbox.

## Shortcuts from any app

| | Default |
| --- | --- |
| Capture an area or window | `Print Screen` |
| Capture the whole screen | `Ctrl+Print Screen` |
| Capture the same area again | `Shift+Print Screen` |
| Start or stop a recording | `Ctrl+Shift+Print Screen` |

They work while Snapter is running, also when it is only in the tray. Turn on *Settings → General → Start with Windows* to have them after every restart.

Change them or turn them off in *Settings → Shortcuts*. If another app already uses one of them when Snapter first starts, it picks a free one instead: `Win+Shift+X` / `F` / `E` / `G`, or `Ctrl+Shift+F9` / `F10` / `F11` / `F12`.

- **Windows opens its Snipping Tool with `Print Screen`** on many computers. Settings then says so, with a link to the Windows setting that turns it off.
- **Other screenshot apps**, can listen to `Print Screen` without Windows knowing. Then both react. Change the key in one of them.

## Command line

A script, a macro key or a taskbar shortcut can start a capture or a recording. If the app is running, it gets the request.

```text
snapter --capture     pick an area, a window or a screen
snapter --screen      take the screen the pointer is on
snapter --repeat      take the same area as last time
snapter --record      record a video, or stop the recording
snapter --minimized   start in the tray
snapter --help
```

The program is `%LOCALAPPDATA%\Snapter\snapter.exe`.

## AI agents

An agent that can run programs, such as Claude Code, can get your captures with `snapter-cli`. Mark up a capture and say *"look at my screenshot and fix what the arrow points at"*, or let the agent ask you to pick something.

1. Turn on *Settings → AI agents → Let AI agents get your captures*. This also puts `snapter-cli` on your PATH.
2. Open your terminal or editor again, so it knows the new PATH.
3. Tell your agent about it, for example in `CLAUDE.md` or `AGENTS.md`:

   ```text
   When I mention a screenshot, run `snapter-cli latest` and open the PNG file it prints.
   If I mean the one I have open in Snapter, run `snapter-cli open` instead.
   To see something on my screen, ask me with `snapter-cli pick`. More: `snapter-cli --help`.
   ```

```text
snapter-cli latest          the newest capture, with your edits
snapter-cli open            the one that is open in the editor, also if it is an older one
snapter-cli pick            asks you to pick an area, a window or a screen
snapter-cli list            the newest captures, with their ids
snapter-cli get <id>        one of them
snapter-cli --help          all options and exit codes
```

All but `list` write a PNG file and print its path. Without `--out <file>`, it goes to `%TEMP%\snapter` and is deleted after a day, the next time an agent gets a picture. A picture larger than 2000 × 2000 pixels is made to fit, unless `--full` is given. `--json` prints the details for scripts.

- **Snapter sends nothing itself, but an agent may.** What it gets usually goes to its AI provider. That is why this is off at first.
- **Agents get the finished picture.** What you blurred or cropped away isn't in it, and there is no option to get the original. Window titles are left out unless the agent asks for them (`--titles`).
- **Agents don't get recordings.** `latest` is the newest picture, also when there is a newer video, and `open` fails while a video is open.
- **You choose what `pick` shows.** The screen says that an AI agent asks, and `Esc` says no. The capture is kept with your others, but your clipboard and the editor stay as they are.
- **This is no lock.** A program that runs as you can also read your files, including the library folder below.

## Where your captures live

```text
%USERPROFILE%\.snapter\
├── config.json              settings, tool styles and window placement
├── library\                 one folder per capture, named after its date and time
│   └── 20261224-153012-481\
│       ├── image.png        the capture as it was taken
│       ├── edits.json       what you drew on it, and the crop, or what is cut out of a recording
│       ├── picture-1.png    a picture you put on it, if it is a canvas
│       ├── Recording 20261224-153012-481.mp4   the video, if it is a recording
│       ├── thumb.png        its preview
│       └── info.json        its size, time and window title, and whether you keep it
└── logs\                    one file per day, kept for 14 days
```

*Settings → Your captures → Open folder* takes you there. Captures older than 60 days go to the Recycle Bin, unless you keep them or turn that off in *Settings*. To back up your captures, copy the folder. To keep it somewhere else, set the environment variable `SNAPTER_HOME`. Outside of your user folder, other users of the computer may be able to open it.

> **Blur, crop and cuts apply to what you copy and save, not to the library.** `image.png`, the pictures on a canvas and the recorded video still have everything in them. Share what you copied or saved, not the library folder. To hide a secret for good, delete the capture and empty the Recycle Bin.
>
> **For a password or a key, a solid box is safer than a blur.** The details are gone from a blur, but someone who knows the font can try out which text would look the same. Choose *Hide with → Solid* in the panel of the Blur tool.

## Not included

No scrolling capture, text recognition or uploads. Recordings have no webcam picture, and can't be drawn on or saved as GIF. There is no version for Linux.

Recording needs the video functions of Windows. On an N edition of Windows, add them first: *Windows Settings → System → Optional features → Media Feature Pack*. Everything else works without them.

## Development

You need [Node.js](https://nodejs.org) 22 or later, [Rust](https://rustup.rs) 1.87 or later, and the Visual Studio C++ build tools, or Xcode's command line tools on a Mac.

```powershell
npm install
npm run app:dev      # run with hot reload
npm test             # UI unit tests
npm run test:rust    # Rust tests
npm run app:build    # release build + installer in target/release/bundle/ (nsis/ or dmg/)
```

Set `SNAPTER_HOME` to a scratch folder while developing, to keep your own captures out of it. See [ARCHITECTURE.md](ARCHITECTURE.md) for how it works and [AGENTS.md](AGENTS.md) for the rules of the code. Changes are in [CHANGELOG.md](CHANGELOG.md).

## License

[MIT](LICENSE)
