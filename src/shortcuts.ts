// System-wide shortcuts (Settings → Shortcuts from any app). They are stored as text such as
// "Super+Shift+KeyX": modifiers, then the key's `KeyboardEvent.code`, which Rust parses
// (`shortcuts.rs`).

import { onMac } from "./platform";

/** What a shortcut needs from a key press. */
export interface KeyPress {
  code: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
}

/**
 * What a key types, in lower case. Where that isn't a Latin letter or digit, as on a Russian or Greek
 * keyboard, it is the one in the same place on a US keyboard: the app's own keys have to work there,
 * too.
 */
export function keyOf({ key, code }: { key: string; code: string }): string {
  const typed = key.toLowerCase();
  // Names of keys, such as "Escape", are ASCII as well.
  if (/^[\x00-\x7f]*$/.test(typed)) return typed;
  if (code === "Comma") return ",";
  return /^(?:Key|Digit)(.)$/.exec(code)?.[1]?.toLowerCase() ?? typed;
}

/** Keys that can end a system-wide shortcut (Escape, Tab and Backspace are for the recorder). */
const KEY =
  /^(Key[A-Z]|Digit[0-9]|F([1-9]|1[0-9]|2[0-4])|Numpad([0-9]|Add|Decimal|Divide|Enter|Equal|Multiply|Subtract)|Arrow(Up|Down|Left|Right)|Space|Enter|Delete|Insert|Home|End|PageUp|PageDown|Backquote|Backslash|BracketLeft|BracketRight|Comma|Equal|Minus|Period|Quote|Semicolon|Slash|Pause|PrintScreen|ScrollLock)$/;

/**
 * A key press as a shortcut ("Ctrl+Alt+KeyN"), or null if it can't be one: a modifier on its
 * own, a key Rust doesn't know, or no Ctrl, Alt or Windows key (a shortcut on a plain or Shift
 * key would stop that key from being typed anywhere). Print Screen types nothing, so it needs none.
 */
export function toShortcut(e: KeyPress): string | null {
  if (!KEY.test(e.code)) return null;
  if (!(e.ctrlKey || e.altKey || e.metaKey) && e.code !== "PrintScreen") return null;
  const parts: string[] = [];
  if (e.metaKey) parts.push("Super");
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  parts.push(e.code);
  return parts.join("+");
}

// How Windows and macOS order modifiers, and what they are called there.
const ON_WINDOWS = { Super: "Win", Ctrl: "Ctrl", Alt: "Alt", Shift: "Shift" };
const ON_MAC = { Ctrl: "⌃", Alt: "⌥", Shift: "⇧", Super: "⌘" };
const MODIFIERS: Record<string, string> = { SUPER: "Super", CTRL: "Ctrl", CONTROL: "Ctrl", ALT: "Alt", SHIFT: "Shift" };
const SYMBOLS: Record<string, string> = {
  BACKQUOTE: "`",
  BACKSLASH: "\\",
  BRACKETLEFT: "[",
  BRACKETRIGHT: "]",
  COMMA: ",",
  EQUAL: "=",
  MINUS: "-",
  PERIOD: ".",
  QUOTE: "'",
  SEMICOLON: ";",
  SLASH: "/",
  ARROWUP: "↑",
  ARROWDOWN: "↓",
  ARROWLEFT: "←",
  ARROWRIGHT: "→",
};

/** How a stored shortcut reads: "Win+Shift+X", on a Mac "⇧⌘X", or "Off" when empty. */
export function shortcutLabel(shortcut: string): string {
  if (!shortcut) return "Off";
  const parts = shortcut.split("+").map((p) => p.trim().toUpperCase());
  const key = parts.pop() ?? "";
  const mods = parts.map((m) => MODIFIERS[m]);
  const names = Object.entries(onMac() ? ON_MAC : ON_WINDOWS);
  const sorted = names.filter(([m]) => mods.includes(m)).map(([, name]) => name);
  return [...sorted, keyLabel(key)].join(onMac() ? "" : "+");
}

/** "KEYN" -> "N", "DIGIT1" -> "1", "COMMA" -> ",", "NUMPAD5" -> "Num 5", "PAGEUP" -> "PageUp". */
function keyLabel(key: string): string {
  if (SYMBOLS[key]) return SYMBOLS[key];
  const short = key.replace(/^(KEY|DIGIT)(?=.$)/, "");
  if (short.length === 1) return short;
  if (short.startsWith("NUMPAD")) return `Num ${titleCase(short.slice(6))}`;
  return NAMES[short] ?? titleCase(short);
}

const NAMES: Record<string, string> = {
  PAGEUP: "PageUp",
  PAGEDOWN: "PageDown",
  PRINTSCREEN: "Print Screen",
  SCROLLLOCK: "ScrollLock",
};

function titleCase(word: string): string {
  return word.charAt(0) + word.slice(1).toLowerCase();
}
