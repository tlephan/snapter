// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import { api } from "./api";
import { SettingsDialog, tabAfter } from "./settings";
import { openPage, settle, useMac } from "./test-page";
import type { Settings, ShortcutProblems } from "./types";
import { byId } from "./ui";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => undefined) }));

const settings: Settings = {
  theme: "light",
  captureShortcut: "PrintScreen",
  screenShortcut: "Ctrl+PrintScreen",
  repeatShortcut: "",
  recordShortcut: "",
  openEditor: true,
  autoCopy: true,
  includePointer: false,
  recordSound: true,
  recordMicrophone: false,
  recordPointer: true,
  showCaptures: true,
  capturesPosition: "bottom",
  closeToTray: true,
  launchAtStartup: false,
  autoDelete: true,
  agentAccess: false,
  checkUpdates: true,
};
const fine: ShortcutProblems = { unavailableShortcuts: [], printScreenTaken: false };

let applied: ReturnType<typeof vi.fn<(settings: Settings, problems: ShortcutProblems) => void>>;
let save: MockInstance<typeof api.saveSettings>;
let paused: MockInstance<typeof api.pauseShortcuts>;
const dialog = () => byId<HTMLDialogElement>("settings");
const field = (name: string) => dialog().querySelector<HTMLElement>(`.shortcut-field[data-setting="${name}"]`)!;
const keyButton = (name: string) => field(name).querySelector<HTMLButtonElement>(".shortcut-key")!;
const toggle = (name: string) => dialog().querySelector<HTMLInputElement>(`input[data-setting="${name}"]`)!;
const note = () => (byId("shortcut-note").hidden ? null : byId("shortcut-note").textContent);
const make = (change: Partial<Settings> = {}, problems: Partial<ShortcutProblems> = {}) =>
  new SettingsDialog({ ...settings, ...change }, { ...fine, ...problems }, applied);
const press = async (init: KeyboardEventInit, type = "keydown") => {
  const e = new KeyboardEvent(type, { cancelable: true, ...init });
  window.dispatchEvent(e);
  await settle();
  return e.defaultPrevented;
};

beforeEach(() => {
  openPage();
  applied = vi.fn();
  save = vi.spyOn(api, "saveSettings").mockImplementation(async (wanted) => ({ ...fine, settings: wanted }));
  paused = vi.spyOn(api, "pauseShortcuts").mockResolvedValue();
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the dialog", () => {
  it("shows the settings as they are", () => {
    make({ openEditor: false });
    expect(toggle("openEditor").checked).toBe(false);
    expect(toggle("autoCopy").disabled, "it is always on without the editor").toBe(true);
    expect(byId("theme").querySelector<HTMLElement>('[aria-pressed="true"]')!.dataset.value).toBe("light");
    expect(keyButton("captureShortcut").textContent).toBe("Print Screen");
    const off = (name: string) => field(name).querySelector<HTMLElement>(".shortcut-off")!.hidden;
    expect([off("captureShortcut"), off("repeatShortcut")]).toEqual([false, true]);
    expect([note(), byId("snipping-note").hidden]).toEqual([null, true]);
  });

  it("says which shortcuts don't work", () => {
    make({}, { unavailableShortcuts: ["Ctrl+PrintScreen"], printScreenTaken: true });
    expect(note()).toBe("Another app uses Ctrl+Print Screen, so it doesn't work here. Choose other keys.");
    expect(byId("snipping-note").hidden).toBe(false);
    expect(field("screenShortcut").classList.contains("unavailable")).toBe(true);
    expect(field("captureShortcut").classList.contains("unavailable")).toBe(false);
    const open = vi.spyOn(api, "openKeyboardSettings").mockResolvedValue();
    byId("btn-keyboard-settings").click();
    expect(open).toHaveBeenCalledOnce();
  });

  it("lists the keys that this system has", () => {
    const listed = () => [...byId("keys").querySelectorAll("kbd")].map((kbd) => kbd.textContent);
    make();
    expect(listed()).toContain("Ctrl+Z / Ctrl+Y");
    expect(listed()).toContain("I / O");
    openPage();
    useMac();
    make();
    expect(listed()).toContain("⌘Z / ⌘Y");
    expect(listed()).toContain("I / O");
  });

  it("opens once, and closes with its button or a click beside it", () => {
    const it = make();
    it.open();
    const show = vi.spyOn(dialog(), "showModal");
    it.open();
    expect([it.isOpen, show.mock.calls.length]).toEqual([true, 0]);
    byId("theme").dispatchEvent(new Event("pointerdown", { bubbles: true }));
    expect(it.isOpen).toBe(true);
    dialog().dispatchEvent(new Event("pointerdown"));
    expect(it.isOpen).toBe(false);
    it.open();
    byId("btn-settings-close").click();
    expect(it.isOpen).toBe(false);
  });

  it("shows one tab at a time", () => {
    const it = make();
    const tab = (name: string) => byId<HTMLButtonElement>(`tab-${name}`);
    const shown = () => [...byId("settings-panels").children].filter((panel) => !(panel as HTMLElement).hidden).map((panel) => panel.id);
    const selected = () => [...byId("settings-tabs").children].filter((el) => el.getAttribute("aria-selected") === "true").map((el) => el.id);
    expect([shown(), selected()]).toEqual([["settings-panel-general"], ["tab-general"]]);
    // Every tab has its panel, and every setting is in one.
    for (const el of byId("settings-tabs").children) expect(byId(el.getAttribute("aria-controls")!).getAttribute("aria-labelledby")).toBe(el.id);
    expect(byId("settings-panels").children.length).toBe(byId("settings-tabs").children.length);

    tab("shortcuts").click();
    expect([shown(), selected()]).toEqual([["settings-panel-shortcuts"], ["tab-shortcuts"]]);
    expect([tab("shortcuts").tabIndex, tab("general").tabIndex]).toEqual([0, -1]);

    const key = new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true });
    tab("shortcuts").dispatchEvent(key);
    expect([shown(), key.defaultPrevented, document.activeElement?.id]).toEqual([["settings-panel-agents"], true, "tab-agents"]);
    const other = new KeyboardEvent("keydown", { key: "a", bubbles: true, cancelable: true });
    tab("agents").dispatchEvent(other);
    expect([shown(), other.defaultPrevented]).toEqual([["settings-panel-agents"], false]);

    // It opens again where it was left.
    it.open();
    expect([shown(), document.activeElement?.id]).toEqual([["settings-panel-agents"], "tab-agents"]);
  });

  it("stays where it is when its tab is clicked again, or a place between the tabs", () => {
    make();
    const panels = byId("settings-panels");
    panels.scrollTop = 50;
    byId("tab-general").click();
    byId("settings-tabs").click();
    expect([panels.scrollTop, byId("settings-panel-general").hidden]).toEqual([50, false]);
    byId("tab-about").click();
    expect([panels.scrollTop, byId("settings-panel-general").hidden], "another one starts at its top").toEqual([0, true]);
  });

  it("goes through the tabs with the keys", () => {
    const tabs = ["a", "b", "c"];
    expect(tabAfter(tabs, "a", "ArrowDown")).toBe("b");
    expect(tabAfter(tabs, "c", "ArrowDown")).toBe("a");
    expect(tabAfter(tabs, "a", "ArrowUp")).toBe("c");
    expect([tabAfter(tabs, "b", "Home"), tabAfter(tabs, "b", "End")]).toEqual(["a", "c"]);
    expect([tabAfter(tabs, "b", "Enter"), tabAfter(tabs, "b", "constructor"), tabAfter([], "b", "Home")]).toEqual([null, null, null]);
  });

  it("marks the tab of the shortcuts when one doesn't work", () => {
    const marked = () => byId("tab-shortcuts").classList.contains("attention");
    make();
    expect(marked()).toBe(false);
    openPage();
    make({}, { unavailableShortcuts: ["Ctrl+PrintScreen"] });
    expect(marked()).toBe(true);
  });

  it("saves a change right away", async () => {
    make();
    toggle("includePointer").checked = true;
    toggle("includePointer").dispatchEvent(new Event("change", { bubbles: true }));
    byId("theme").querySelector<HTMLElement>('[data-value="dark"]')!.click();
    field("captureShortcut").querySelector<HTMLElement>(".shortcut-off")!.click();
    // Not a setting.
    byId("keys").dispatchEvent(new Event("change", { bubbles: true }));
    await settle();
    expect(save).toHaveBeenCalledTimes(3);
    expect(save.mock.calls[0]![0]).toMatchObject({ includePointer: true });
    expect(save.mock.calls[1]![0]).toMatchObject({ theme: "dark" });
    expect(save.mock.calls[2]![0]).toMatchObject({ captureShortcut: "" });
    expect(applied).toHaveBeenCalledTimes(3);
  });

  it("lets old captures be kept", async () => {
    make();
    expect(toggle("autoDelete").checked).toBe(true);
    toggle("autoDelete").click();
    await settle();
    expect(save.mock.calls[0]![0]).toMatchObject({ autoDelete: false });
    expect(toggle("autoDelete").checked).toBe(false);
  });

  it("says that there is a new version, and where to get it", async () => {
    const it = make();
    const marked = () => byId("tab-about").classList.contains("attention");
    expect([byId("update").hidden, marked()]).toEqual([true, false]);
    it.showUpdate("1.3.0");
    expect([byId("update").hidden, marked()]).toEqual([false, true]);
    expect(byId("update").textContent).toBe("Snapter 1.3.0 is available. Download");
    const open = vi.spyOn(api, "openDownloadPage").mockResolvedValue();
    byId("btn-download").click();
    expect(open).toHaveBeenCalledOnce();
    it.showUpdate(null);
    expect([byId("update").hidden, marked()]).toEqual([true, false]);
  });

  it("puts the captures elsewhere, and shows them there", async () => {
    make({ showCaptures: false });
    const chosen = () => byId("captures-position").querySelector<HTMLElement>('[aria-pressed="true"]')!.dataset.value;
    expect(chosen()).toBe("bottom");
    byId("captures-position").querySelector<HTMLElement>('[data-value="left"]')!.click();
    await settle();
    expect(save.mock.calls[0]![0]).toMatchObject({ capturesPosition: "left", showCaptures: true });
    expect(chosen()).toBe("left");
  });

  it("goes back to what is saved when that fails", async () => {
    make();
    save.mockRejectedValue("disk full");
    toggle("includePointer").checked = true;
    toggle("includePointer").dispatchEvent(new Event("change", { bubbles: true }));
    await settle();
    expect(toggle("includePointer").checked).toBe(false);
    expect(byId("toasts").textContent).toBe("Couldn't save the settings: disk full");
    expect(applied).not.toHaveBeenCalled();
  });
});

describe("recording a shortcut", () => {
  it("takes the next keys that can be one", async () => {
    make();
    keyButton("repeatShortcut").click();
    expect(keyButton("repeatShortcut").textContent).toBe("Press the new keys…");
    expect(paused).toHaveBeenLastCalledWith(true);
    expect(await press({ code: "ControlLeft", key: "Control", ctrlKey: true }), "not typed into the page").toBe(true);
    expect(save).not.toHaveBeenCalled();
    expect(await press({ code: "KeyR", key: "r", ctrlKey: true }, "keyup"), "of a key pressed before").toBe(false);
    await press({ code: "KeyR", key: "r", ctrlKey: true, altKey: true });
    expect(save.mock.calls[0]![0]).toMatchObject({ repeatShortcut: "Ctrl+Alt+KeyR" });
    expect(keyButton("repeatShortcut").textContent).toBe("Ctrl+Alt+R");
    expect(keyButton("repeatShortcut").classList.contains("recording")).toBe(false);
    expect(paused).toHaveBeenLastCalledWith(false);
    await press({ code: "KeyX", key: "x", ctrlKey: true });
    expect(save, "no longer recording").toHaveBeenCalledTimes(1);
  });

  it("goes on when a setting is changed elsewhere, and keeps that change", async () => {
    const it = make();
    const button = keyButton("repeatShortcut");
    button.click();
    it.update({ ...settings, recordMicrophone: true });
    expect([button.textContent, button.classList.contains("recording")]).toEqual(["Press the new keys…", true]);
    expect(applied.mock.lastCall![0]).toMatchObject({ recordMicrophone: true });
    await press({ code: "KeyR", key: "r", ctrlKey: true, altKey: true });
    expect(save.mock.lastCall![0]).toMatchObject({ repeatShortcut: "Ctrl+Alt+KeyR", recordMicrophone: true });
    expect(toggle("recordMicrophone").checked).toBe(true);
  });

  it("takes Print Screen when it is let go", async () => {
    make();
    keyButton("captureShortcut").click();
    await press({ code: "PrintScreen", key: "PrintScreen", shiftKey: true }, "keyup");
    expect(save.mock.calls[0]![0]).toMatchObject({ captureShortcut: "Shift+PrintScreen" });
  });

  it("ends with Esc, another field, or when the window or dialog is left", async () => {
    const it = make();
    const button = keyButton("captureShortcut");
    const ends: Record<string, () => unknown> = {
      Esc: () => press({ key: "Escape", code: "Escape" }),
      window: () => window.dispatchEvent(new Event("blur")),
      button: () => button.dispatchEvent(new Event("blur")),
      dialog: () => dialog().close(),
      field: () => keyButton("screenShortcut").click(),
    };
    for (const [name, end] of Object.entries(ends)) {
      it.open();
      button.click();
      expect(button.classList.contains("recording"), name).toBe(true);
      await end();
      await settle();
      expect(button.classList.contains("recording"), name).toBe(false);
      expect(button.textContent, name).toBe("Print Screen");
    }
    expect(save).not.toHaveBeenCalled();
  });

  it("says when another app has it", async () => {
    make();
    save.mockResolvedValue({ ...fine, settings });
    keyButton("captureShortcut").click();
    await press({ code: "KeyG", key: "g", altKey: true });
    expect(note()).toBe("Another app uses Alt+G. Choose other keys.");
  });
});
