# Changelog

## Unreleased

- **Snapter tells you when there is a new version.** Once a day it asks GitHub for the newest one. If there is one, it says so once, and *Settings* has a dot until you install it. *Download* opens the page with the installer; nothing is downloaded or installed by itself.
- **This is the first time that Snapter uses the network.** It says nothing about you or your captures. To turn it off, use *Settings → About → Check for new versions*. Snapter then never goes online, as before.

## 0.10.3 - 2026-12-30

- **Settings are in tabs:** *General*, *Capture*, *Recording*, *Shortcuts*, *AI agents*, *Your captures* and *About*, in a list on the left. The tab of the shortcuts has a dot when one of them doesn't work.
- **A damaged `edits.json` can no longer keep a capture from opening:** an item that is placed impossibly far away, or has a style that its kind doesn't have, is left out or opened without it. A text with a great many lines no longer stops the editor.
- **`snapter-cli` can't wear the app out:** it answers at most 16 programs at a time, so one that connects again and again without asking anything no longer uses up the app's threads.
- **A little faster:** saving and copying a capture, opening an older one, recording without the pointer or without sound, and hovering over long pen strokes.
- This version comes with an installer for Windows only.

## 0.10.2 - 2026-12-29

- **Copy and paste what you drew:** select a shape, a text or several things, press `Ctrl+C`, then `Ctrl+V` for each copy you want on the same capture. Other apps still get the finished picture from `Ctrl+C`, and a picture you copied since then is pasted as before.
- This version comes with an installer for Windows only.

## 0.10.1 - 2026-12-29

- **The app is the same as 0.10.0.** Only the version is new. What changed since 0.9.0 is listed under 0.10.0 in CHANGELOG.md.
- This version comes with an installer for Windows only.

## 0.10.0 - 2026-12-28

- **Snapter records videos on the Mac, too:** an area, a window or the whole screen, with the sound the Mac plays, the microphone and the pointer. An area can be on several screens. Cut out what doesn't belong, copy it or save it, all as on Windows. The shortcut is `Control+Shift+5`. If you had 0.9.0, set it yourself: *Settings → Shortcuts*. See *On a Mac* in the README for what macOS asks you to allow.
- **AI agents can get your captures on the Mac, too,** if you want: turn on *Settings → AI agents → Let AI agents get your captures*. It works as on Windows, with the same program `snapter-cli`.
- **Quitting Snapter from the Dock, logging out and shutting down no longer lose the last edits on a Mac.** Your Mac waits until they are saved.
- **Other users of your Mac can't open your captures any more.** macOS lets them look into a new folder unless an app closes it, and `~/.snapter` wasn't closed. The next start does that. The folder with the pictures for AI agents is closed, too. A folder you made yourself and named in `SNAPTER_HOME` stays as it is.
- **Turning off *Let AI agents get your captures* also stops what an agent has already asked for.** Before, a request that was still waiting got its capture.
- The captures on the left take a bit less room, so there is more for the picture.

## 0.9.0 - 2026-12-25

- **Snapter comes to the Mac,** starting with captures: an area, a window or the whole screen, copied right away and open in the same editor. The shortcuts are `Control+Shift+4`, `3` and `2`. It needs macOS 14 and an Apple chip. Recording and AI agents aren't there yet. See *On a Mac* in the README for the first start.
- **Keep a capture for good:** point at its preview and click the bookmark. It then stays when captures older than 60 days are deleted.
- **Select several things you drew:** drag a frame around them with *Select*, or add one after the other with `Shift+click`. While you are zoomed in, dragging the empty part still moves the view; hold `Shift` for the frame.
- **Hide something with a black box:** choose *Hide with → Solid* in the panel of the Blur tool. For a password, that is safer than a blur.
- Steps are numbered again when you delete one, so no number is missing.
- New command `snapter-cli open` for AI agents: the capture that is open in the editor, also if it isn't the newest.
- Several pictures dropped, pasted or opened at once are all added. Before, only the first one was, without a word.
- The keys for tools, copying, undo and so on also work on keyboards without Latin letters, such as Russian or Greek ones.

## 0.8.1 - 2026-12-25

- **Captures and recordings older than 60 days now go to the Recycle Bin by themselves.** This is on unless you turn it off: *Settings → Your captures → Delete captures older than 60 days*. The capture that is open stays.
- **A recording no longer breaks off when the mouse is to the right of the recorded area.** With the pointer in the video, it failed and couldn't be played.
- **A computer that sleeps during a recording no longer ends it.** The time asleep is left out.
- **Delete removes what you drew, not the whole capture.** After a click on a capture at the side, `Delete` still went to that capture while you drew on the picture. For the same reason, `Enter` now applies a crop right after you drag it. Holding `Delete` down no longer deletes one capture after another.
- **Deleting never skips the Recycle Bin.** Where there is none, such as on a network drive, Windows deleted a capture for good. Now it stays, and Snapter says why.
- **Quitting waits for a file that is being copied or saved,** instead of leaving half of it.
- `F5` and `Ctrl+R` no longer load the window again while you type a text, which lost it.
- Text and step numbers stay at the pointer when you drag while placing them.
- A change could be lost if you kept drawing while Snapter was still saving another capture.
- AI agents no longer get the open capture if some of what you drew on it can't be read, since a blur may be missing. For other captures, this was so before.
- A click on one of the lower switches in Settings no longer pushes the title and half of the settings out of the window.
- Captures and settings from versions before 0.6.0 no longer move over by themselves. If you still use one of those, install 0.8.0 first and start it once.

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

- The app, its programs and its folder now have their final names: `snapter`, `snapter-cli`, `.snapter` in your user folder, and the variable `SNAPTER_HOME`.

## 0.5.1 - 2026-12-24

- **Blur also hides what is on a see-through picture.** On an opened or pasted picture with a transparent background, text under a blur could still be read in the copied and saved picture. Captures of the screen were not affected. If you shared such a picture, look at it again.
- A blur now covers every pixel it touches. Its outermost row could be half visible.
- **Copied captures stay on this computer.** If Windows syncs your clipboard across your devices, it no longer uploads what Snapter copies. The clipboard history (`Win+V`) works as before.
- Dragging a large area to capture, and drawing on a capture with several blurs, is smoother.
- Less memory while the app is in the tray: it no longer keeps a second copy of the open capture.
- `snapter-cli` only accepts answers from an app of the same Windows user. Several agents can ask for the same capture at once without damaging the file.

## 0.5.0 - 2026-12-24

- **AI agents can get your captures.** Agents such as Claude Code can run the new program `snapter-cli` to read your newest capture with everything you drew on it, or to ask you to pick an area. It is off until you turn on *Settings → AI agents*. They get the finished picture only: what you blurred or cropped away stays hidden.

## 0.4.0 - 2026-12-24

- **Line styles for everything that draws a line:** arrows, lines, boxes, ellipses and the pen can now be dashed or dotted too, not only the highlighter. With several of them selected, *Line style* changes them all.

## 0.3.0 - 2026-12-24

- **Line styles for the highlighter:** solid, dashed, dotted, or a mix of dots and dashes. Choose one below *Width* in the panel, also for highlights you drew earlier.
- `Esc` closes the *Capture* menu, and the arrow keys no longer move what is selected while that menu is open.

## 0.2.0 - 2026-12-24

- A more compact window: the toolbar, the panel, the captures and the settings take less room, and the picture gets more. The tools and the other buttons at the top are icons with their name below; point at one to see its key.
- **Blank canvas:** `Ctrl+N` or the button next to *Capture*. Paste or drop pictures onto it, move and resize them, and draw on them with every tool.
- Capture in 5 or 10 seconds, besides 3, from the *Capture* menu and the tray icon. Another capture takes the place of one that is still waiting, so `Print Screen` works meanwhile.
- `Ctrl+A` selects everything you drew on a capture, to move, nudge, recolor, duplicate, stack or delete it together.
- The picker for other colors is no longer cut off at the edge of the window, and Settings has a new icon.
- The row of captures along the bottom can be hidden and shown again, with the arrow next to *All captures*. The app remembers it.

## 0.1.0 - 2026-12-24

First version.

- Capture an area, a window or a whole screen with one key, with a magnifier and the size at the pointer. Capture the same area again, or after 3 seconds.
- Captures are copied to the clipboard and open in the editor.
- Editor with arrows, text, callouts, rectangles, ellipses, lines, pen, highlighter, step numbers, blur and crop. Everything can be changed or undone later.
- Library of all captures, saved as you edit. Deleted captures go to the Recycle Bin.
- Copy the result, or save it as PNG or JPEG. Paste, open or drop other pictures.
- Tray icon, shortcuts from any app, start with Windows, light and dark theme, and command-line options.
