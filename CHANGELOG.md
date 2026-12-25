# Changelog

## Unreleased

## 0.8.0 - 2026-12-25

- **Record a video:** the new *Record* button next to *Capture*, `Ctrl+Shift+Print Screen` in any app, or the tray menu. Pick an area, a window or the whole screen, choose whether the computer's sound, the microphone and the mouse pointer are in it, and press *Record*. A small bar lets you pause, stop or discard it, and never shows in the video.
- **Cut what doesn't belong:** a recording opens in a player. Select a part to cut it out, or to keep only that. The original stays as it is, so you can restore what you cut out at any time. Copy the result as a file, save it as MP4, or make a capture of a single frame to draw on.
- Recordings are kept on this computer beside your captures. AI agents don't get them.
- New command `snapter --record`, which starts a recording or stops it.
- **Your captures are on the left** of the picture unless you choose otherwise. If you used 0.7.0, they stay where they are. To move them, choose *Settings → All captures panel*.

## 0.7.0 - 2026-12-25

- **Captures on the left:** choose *Settings → All captures panel → Left side* to have your captures in a column beside the picture. The size and the zoom stay in a slim bar at the bottom. The arrow next to *All captures* hides the column and shows it again.
- The Settings window is wider.

## 0.6.0 - 2026-12-24

- **The app is now called Snapter.** Until now it was Snaparrow. Your captures and settings move from `.snaparrow` to `.snapter` in your user folder the first time it starts. Quit Snaparrow from its tray icon before that. Snapter installs beside it, so uninstall Snaparrow afterwards.
- The programs are now `snapter` and `snapter-cli`, and the variable for another data folder is `SNAPTER_HOME`. Change the old names in your scripts, and in what you told your AI agents. `SNAPARROW_HOME` still works.

## 0.5.1 - 2026-12-24

- **Blur also hides what is on a see-through picture.** On an opened or pasted picture with a transparent background, text under a blur could still be read in the copied and saved picture. Captures of the screen were not affected. If you shared such a picture, look at it again.
- A blur now covers every pixel it touches. Its outermost row could be half visible.
- **Copied captures stay on this computer.** If Windows syncs your clipboard across your devices, it no longer uploads what Snaparrow copies. The clipboard history (`Win+V`) works as before.
- Dragging a large area to capture, and drawing on a capture with several blurs, is smoother.
- Less memory while the app is in the tray: it no longer keeps a second copy of the open capture.
- `snaparrow-cli` only accepts answers from an app of the same Windows user. Several agents can ask for the same capture at once without damaging the file.

## 0.5.0 - 2026-12-24

- **AI agents can get your captures.** Agents such as Claude Code can run the new program `snaparrow-cli` to read your newest capture with everything you drew on it, or to ask you to pick an area. It is off until you turn on *Settings → AI agents*. They get the finished picture only: what you blurred or cropped away stays hidden.

## 0.4.0 - 2026-12-24

- **Line styles for everything that draws a line:** arrows, lines, boxes, ellipses and the pen can now be dashed or dotted too, not only the highlighter. With several of them selected, *Line style* changes them all.

## 0.3.0 - 2026-12-24

- **Line styles for the highlighter:** solid, dashed, dotted, or a mix of dots and dashes. Choose one below *Width* in the panel, also for highlights you drew earlier.
- `Esc` closes the *Capture* menu, and the arrow keys no longer move what is selected while that menu is open.

## 0.2.0 - 2026-12-24

- **The app is now called Snaparrow.** Until now it was Shotboard. Your captures and settings move from `.shotboard` to `.snaparrow` in your user folder the first time it starts. Quit Shotboard from its tray icon before that.
- A more compact window: the toolbar, the panel, the captures and the settings take less room, and the picture gets more. The tools and the other buttons at the top are icons with their name below; point at one to see its key.
- **Blank canvas:** `Ctrl+N` or the button next to *Capture*. Paste or drop pictures onto it, move and resize them, and draw on them with every tool.
- Capture in 5 or 10 seconds, besides 3, from the *Capture* menu and the tray icon. Another capture takes the place of one that is still waiting, so `Print Screen` works meanwhile.
- `Ctrl+A` selects everything you drew on a capture, to move, nudge, recolor, duplicate, stack or delete it together.
- The picker for other colors is no longer cut off at the edge of the window, and Settings has a new icon.
- The row of captures along the bottom can be hidden and shown again, with the arrow next to *All captures*. The app remembers it.

## 0.1.0 - 2026-12-24

First version, called Shotboard.

- Capture an area, a window or a whole screen with one key, with a magnifier and the size at the pointer. Capture the same area again, or after 3 seconds.
- Captures are copied to the clipboard and open in the editor.
- Editor with arrows, text, callouts, rectangles, ellipses, lines, pen, highlighter, step numbers, blur and crop. Everything can be changed or undone later.
- Library of all captures, saved as you edit. Deleted captures go to the Recycle Bin.
- Copy the result, or save it as PNG or JPEG. Paste, open or drop other pictures.
- Tray icon, shortcuts from any app, start with Windows, light and dark theme, and command-line options.
