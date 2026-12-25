import { afterEach, expect, it, vi } from "vitest";
import { shortcutLabel, toShortcut, type KeyPress } from "./shortcuts";

const press = (code: string, mods: Partial<KeyPress> = {}): KeyPress => ({
  code,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  ...mods,
});

afterEach(() => vi.unstubAllGlobals());

it("records modifiers, then the key's code, as Rust parses them", () => {
  // The same text as the defaults (shortcuts.rs), so the two compare equal.
  expect(toShortcut(press("PrintScreen"))).toBe("PrintScreen");
  expect(toShortcut(press("PrintScreen", { shiftKey: true }))).toBe("Shift+PrintScreen");
  expect(toShortcut(press("KeyX", { metaKey: true, shiftKey: true }))).toBe("Super+Shift+KeyX");
  expect(toShortcut(press("F9", { ctrlKey: true, shiftKey: true }))).toBe("Ctrl+Shift+F9");
  expect(toShortcut(press("Space", { ctrlKey: true, altKey: true }))).toBe("Ctrl+Alt+Space");
});

it("refuses what can't be a system-wide shortcut", () => {
  for (const [code, mods] of [
    ["KeyN", {}],
    ["KeyN", { shiftKey: true }],
    ["ControlLeft", { ctrlKey: true }],
    ["Escape", { ctrlKey: true }],
    ["Tab", { altKey: true }],
    ["IntlBackslash", { ctrlKey: true }],
  ] as const) {
    expect(toShortcut(press(code, mods)), code).toBeNull();
  }
});

it("reads the way Windows writes shortcuts", () => {
  expect(shortcutLabel("Shift+Super+KeyX")).toBe("Win+Shift+X");
  expect(shortcutLabel("Ctrl+PrintScreen")).toBe("Ctrl+Print Screen");
  expect(shortcutLabel("ctrl+alt+comma")).toBe("Ctrl+Alt+,");
  expect(shortcutLabel("Ctrl+Numpad5")).toBe("Ctrl+Num 5");
  expect(shortcutLabel("Alt+NumpadAdd")).toBe("Alt+Num Add");
  expect(shortcutLabel("Ctrl+Space")).toBe("Ctrl+Space");
  expect(shortcutLabel("Control+F12")).toBe("Ctrl+F12");
  expect(shortcutLabel("")).toBe("Off");
});

it("reads the way a Mac writes shortcuts, on one", () => {
  vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)" });
  expect(shortcutLabel("Ctrl+Shift+Digit4")).toBe("⌃⇧4");
  expect(shortcutLabel("Super+Shift+Alt+KeyX")).toBe("⌥⇧⌘X");
  expect(shortcutLabel("Ctrl+Shift+F9")).toBe("⌃⇧F9");
  expect(shortcutLabel("")).toBe("Off");
});
