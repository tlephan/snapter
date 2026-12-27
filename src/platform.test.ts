// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import html from "../index.html?raw";
import { adapt, isCommand, local, onMac } from "./platform";
import { openPage, useMac } from "./test-page";

const held = (keys: object) => ({ ctrlKey: false, metaKey: false, ...keys });
/** What can be read on the page, without what is hidden on a Mac. */
const shown = () => {
  const texts: string[] = [];
  for (const el of document.body.querySelectorAll("*")) {
    if (el.closest(".windows-only")) continue;
    texts.push(el.getAttribute("title") ?? "", el.getAttribute("aria-label") ?? "");
    for (const node of el.childNodes) if (node.nodeType === Node.TEXT_NODE) texts.push(node.nodeValue ?? "");
  }
  return texts.map((text) => text.trim()).filter(Boolean).join("\n");
};

beforeEach(() => void openPage());
afterEach(() => vi.unstubAllGlobals());

describe("on Windows", () => {
  it("leaves the page as it is", () => {
    const before = document.body.innerHTML;
    adapt();
    expect(onMac()).toBe(false);
    expect(document.body.innerHTML).toBe(before);
    expect(document.documentElement.dataset.os).toBeUndefined();
    expect(local("Save (Ctrl+S)")).toBe("Save (Ctrl+S)");
  });

  it("has Ctrl for commands", () => {
    expect([held({ ctrlKey: true }), held({ metaKey: true }), held({})].map(isCommand)).toEqual([true, false, false]);
  });
});

describe("on a Mac", () => {
  beforeEach(useMac);

  it("has Command for commands, and Control for the system", () => {
    expect([held({ metaKey: true }), held({ ctrlKey: true }), held({ metaKey: true, ctrlKey: true })].map(isCommand)).toEqual([true, false, false]);
  });

  it("says nothing about Windows", () => {
    adapt();
    expect(document.documentElement.dataset.os).toBe("mac");
    expect(shown()).not.toMatch(/Windows|Ctrl|\bWin\b|\bAlt\b|Print Screen|Recycle|tray/i);
    expect(document.getElementById("btn-copy")!.title).toBe("Copy the picture with everything on it (⌘C)");
    expect(document.getElementById("btn-zoom-in")!.title).toBe("Zoom in (⌘+)");
    expect(shown()).toContain("Open at login");
    expect(shown()).toContain("Let AI agents get your captures");
    expect(shown()).toContain("Snapter adds a line for snapter-cli to ~/.zprofile. Terminals that are open now find it after you open them again.");
    expect(shown()).toContain("Click one and press the new keys: any key with ⌘, ⌃ or ⌥. Esc cancels.");
  });

  it("knows only words that the page still has", () => {
    adapt();
    const windows = html.replace(/\s+/g, " ");
    for (const phrase of [
      "Close to tray",
      "Quit from the tray icon",
      "Opens quietly in the tray when you sign in",
      "Terminals that are open now find snapter-cli",
      "the Recycle Bin",
    ]) {
      expect(windows, phrase).toContain(phrase);
      expect(shown(), phrase).not.toContain(phrase.trim());
    }
  });
});
