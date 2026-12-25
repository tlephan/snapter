// What is different in the window on a Mac. The page and its texts are written for Windows; `adapt`
// changes them once, before anything is shown.

/** Asked each time, so that a test can have both. */
export const onMac = (): boolean => /\bMacintosh\b/.test(navigator.userAgent);

/** Windows' words, and what they are on a Mac. The first ones win. */
const MAC_WORDS: readonly (readonly [string, string])[] = [
  ["Print Screen, or any key with Ctrl, Alt or Win", "any key with ⌘, ⌃ or ⌥"],
  ["Ctrl+", "⌘"],
  ["the Recycle Bin", "the Trash"],
  ["Close to tray", "Keep running when the window closes"],
  ["Quit from the tray icon", "Quit from the icon in the menu bar"],
  ["Start with Windows", "Open at login"],
  ["Opens quietly in the tray when you sign in", "Opens quietly in the menu bar"],
  // There are no recordings yet.
  ["Every capture and recording is", "Every capture is"],
  ["the original picture or video", "the original picture"],
  ["Recordings, too. ", ""],
];

/** A text of the window in the words of this system. */
export function local(text: string): string {
  if (!onMac()) return text;
  return MAC_WORDS.reduce((said, [windows, mac]) => said.replaceAll(windows, mac), text);
}

/** Whether the key for commands is held: Ctrl, or Command on a Mac. */
export const isCommand = (e: { ctrlKey: boolean; metaKey: boolean }): boolean => (onMac() ? e.metaKey && !e.ctrlKey : e.ctrlKey);

/** Puts the page in the words of this system, and hides what it can't do (`.windows-only`). */
export function adapt(root: HTMLElement = document.documentElement): void {
  if (!onMac()) return;
  root.dataset.os = "mac";
  for (const el of root.querySelectorAll("body *")) {
    for (const name of ["title", "aria-label"]) {
      const text = el.getAttribute(name);
      if (text) el.setAttribute(name, local(text));
    }
    for (const node of el.childNodes) {
      if (node.nodeType === Node.TEXT_NODE && node.nodeValue?.trim()) node.nodeValue = local(node.nodeValue);
    }
  }
}
