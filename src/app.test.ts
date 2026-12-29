// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "./app";
import type { Item } from "./model";
import { VIEW, openPage, settle, useMac, type Page } from "./test-page";
import type { CaptureInfo, Settings } from "./types";
import { byId } from "./ui";

type Handler = (args: Record<string, unknown>, headers: Record<string, string>) => unknown;
const rust = vi.hoisted(() => ({
  handlers: {} as Record<string, unknown>,
  calls: [] as { command: string; args: unknown; headers: Record<string, string> }[],
  listeners: new Map<string, (e: { payload: unknown }) => void>(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (command: string, args: unknown = {}, options: { headers?: Record<string, string> } = {}) => {
    const headers = options.headers ?? {};
    rust.calls.push({ command, args, headers });
    return (rust.handlers[command] as Handler | undefined)?.(args as Record<string, unknown>, headers);
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, f: (e: { payload: unknown }) => void) => void rust.listeners.set(name, f),
}));

const GONE = "This capture is no longer in the library";
const settings: Settings = {
  theme: "system",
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
const capture = (id: string, change: Partial<CaptureInfo> = {}): CaptureInfo => ({
  id,
  created: Date.now(),
  width: 400,
  height: 200,
  title: "",
  canvas: false,
  duration: null,
  keep: false,
  ...change,
});
const rect = { id: 1, type: "rect", x: 20, y: 20, w: 40, h: 40, color: "#112233", shadow: false, size: 10, fill: "solid", lineStyle: "solid" } as Item;
const picture = { id: 2, type: "picture", x: 100, y: 100, w: 40, h: 30, color: "#000000", shadow: false, size: 30, file: "picture-1.png" } as Item;

let captures: CaptureInfo[];
let edits: Record<string, string | null>;

/** Answers a command, or fails it with a string, as Rust does. */
const on = (command: string, f: Handler) => (rust.handlers[command] = f);
const fail = (command: string, message = "disk full") => on(command, () => Promise.reject(message));
const called = (command: string) => rust.calls.filter((c) => c.command === command);
const emit = async (name: string, payload: unknown = null) => {
  rust.listeners.get(name)!({ payload });
  await settle();
};

function imageBytes(width: number, height: number): ArrayBuffer {
  const buffer = new ArrayBuffer(8 + width * height * 4);
  new Uint32Array(buffer, 0, 2).set([width, height]);
  return buffer;
}

async function start(change: { settings?: Partial<Settings>; problems?: object; tools?: unknown } = {}): Promise<App> {
  const all = { ...settings, ...change.settings };
  on("bootstrap", () => ({
    settings: all, tools: change.tools ?? null, captures, pageSize: 60, dataDir: "C:\\data", version: "1.2.3",
    unavailableShortcuts: [], printScreenTaken: false, ...change.problems,
  }));
  const app = new App();
  await app.start();
  await settle();
  return app;
}

const click = async (id: string) => {
  byId(id).click();
  await settle();
};
const key = async (init: KeyboardEventInit, target: EventTarget = document.body) => {
  const e = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(e);
  await settle();
  return e;
};
/** Presses, drags and lets go, in pixels of a picture of 400 × 200 in the middle of the view. */
const drag = async (x1: number, y1: number, x2: number, y2: number) => {
  const send = (type: string, x: number, y: number) =>
    byId("canvas").dispatchEvent(
      new PointerEvent(type, { button: 0, pointerId: 1, offsetX: x + (VIEW.w - 400) / 2, offsetY: y + (VIEW.h - 200) / 2 } as PointerEventInit),
    );
  send("pointerdown", x1, y1);
  send("pointermove", x2, y2);
  send("pointerup", x2, y2);
  await settle();
};
const toasts = () => [...byId("toasts").children].map((el) => el.firstElementChild!.textContent);
const shots = () => [...byId("shots").children].map((el) => (el as HTMLElement).dataset.id);
const current = () => document.querySelector<HTMLElement>(".shot.current")?.dataset.id;
const selected = (id: string) => byId(id).querySelector<HTMLElement>('[aria-pressed="true"]');
const tool = () => selected("tools")?.dataset.tool;
const hidden = (...ids: string[]) => ids.map((id) => byId(id).hidden);
/** Lets edits be saved. */
const pause = async (ms = 500) => {
  await vi.advanceTimersByTimeAsync(ms);
  await settle();
};

beforeEach(() => {
  vi.useFakeTimers();
  openPage();
  rust.calls.length = 0;
  rust.listeners.clear();
  rust.handlers = {};
  captures = [capture("c3"), capture("c2", { title: "Notes" }), capture("c1", { canvas: true })];
  edits = {};
  on("load_image", () => imageBytes(400, 200));
  on("load_edits", ({ id }) => edits[id as string] ?? null);
  on("load_picture", () => new ArrayBuffer(4));
  on("list_captures", () => []);
  on("old_captures", () => []);
});
afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("starting", () => {
  it("opens the last capture and says that it is ready", async () => {
    await start();
    expect(shots()).toEqual(["c3", "c2", "c1"]);
    expect(current()).toBe("c3");
    expect(called("app_ready")).toHaveLength(1);
    expect([byId("version").textContent, byId("data-dir").textContent]).toEqual(["1.2.3", "C:\\data"]);
    expect(byId("status").textContent).toBe("400 × 200");
    expect(hidden("empty", "panel", "btn-row")).toEqual([true, false, false]);
  });

  it("shows what to do when there is no capture", async () => {
    captures = [];
    await start();
    expect(hidden("empty", "panel", "btn-row", "empty-shortcut")).toEqual([false, true, true, false]);
    expect(byId("empty-key").textContent).toBe("Print Screen");
    expect(byId<HTMLButtonElement>("btn-copy").disabled).toBe(true);
    for (const id of ["btn-copy", "btn-save", "btn-undo"]) await click(id);
    await key({ key: "r" });
    await key({ key: "c", ctrlKey: true });
    await key({ key: "s", ctrlKey: true });
    expect(called("copy_image").length + called("save_image").length).toBe(0);
    expect(tool()).toBeUndefined();
  });

  it("says what went wrong, and can still quit", async () => {
    fail("bootstrap", "no config");
    await new App().start();
    expect(toasts()).toEqual(["Snapter couldn't start properly: no config"]);
    expect(called("app_ready")).toHaveLength(1);
    await emit("app:quit-requested");
    expect(called("quit_app")).toHaveLength(1);
  });

  it("continues with a capture that came in meanwhile", async () => {
    let ready = (_: unknown) => {};
    const waiting = new Promise((resolve) => (ready = resolve));
    on("bootstrap", async () => (await waiting, { settings, tools: null, captures, pageSize: 60, dataDir: "", version: "", unavailableShortcuts: [], printScreenTaken: false }));
    const starting = new App().start();
    await settle();
    await emit("capture:new", { capture: capture("c4"), open: true });
    ready(null);
    await starting;
    await settle();
    expect(current()).toBe("c4");
  });

  it("follows the theme and hides shortcuts that don't work", async () => {
    await start({ settings: { theme: "dark" }, problems: { unavailableShortcuts: ["PrintScreen"] } });
    expect(document.documentElement.dataset.theme).toBe("dark");
    const keys = [...document.querySelectorAll<HTMLElement>("[data-shortcut]")].map((el) => [el.textContent, el.hidden]);
    expect(keys.pop(), "recording is off, too").toEqual(["Off", true]);
    expect(keys).toEqual([["Print Screen", true], ["Ctrl+Print Screen", false], ["Off", true]]);
    expect(byId("btn-capture").title).toBe("Capture an area, a window or a screen");
    on("save_settings", ({ settings: wanted }) => ({ settings: wanted, unavailableShortcuts: [], printScreenTaken: false }));
    byId("theme").querySelector<HTMLElement>('[data-value="system"]')!.click();
    await settle();
    expect(document.documentElement.dataset.theme).toBeUndefined();
    expect(byId("btn-capture").title).toContain("(Print Screen in any app)");
  });
});

describe("the system's theme", () => {
  it("is followed as soon as it changes", async () => {
    const page = openPage();
    let changed = () => {};
    vi.stubGlobal("matchMedia", (query: string) => {
      expect(query).toBe("(prefers-color-scheme: dark)");
      return { addEventListener: (_: string, f: () => void) => (changed = f) };
    });
    await start();
    document.documentElement.style.setProperty("--stage", "#101010");
    page.canvas.calls.length = 0;
    changed();
    page.frame();
    expect(page.canvas.of("fillRect")[0]!.with.fillStyle).toBe("#101010");
  });
});

describe("captures", () => {
  it("come in with their pixels first, then their preview", async () => {
    await start();
    await emit("capture:new", { capture: capture("c4"), open: true });
    expect([shots()[0], current()]).toEqual(["c4", "c4"]);
    expect(called("load_edits").map((c) => (c.args as { id: string }).id), "a new one has none").toEqual(["c3"]);
    expect(called("show_window")).toHaveLength(1);
    const image = byId("shots").querySelector("img")!;
    expect(image.hidden).toBe(true);
    await emit("capture:stored", { id: "c4", copied: true, error: null });
    expect(image.hidden).toBe(false);
    expect(byId("status").textContent).toBe("Copied to the clipboard");
    await pause(3000);
    expect(byId("status").textContent).toBe("400 × 200");
    await emit("capture:new", { capture: capture("c5"), open: false });
    expect([shots()[0], current()]).toEqual(["c5", "c4"]);
  });

  it("say what went wrong", async () => {
    await start();
    await emit("capture:stored", { id: "c3", copied: false, error: "disk full" });
    await emit("capture:stored", { id: "", copied: false, error: "no screen" });
    await emit("capture:stored", { id: "c3", copied: false, error: null });
    expect(toasts()).toEqual(["The capture had a problem: disk full", "The capture failed: no screen"]);
  });

  it("open with a click, with their edits", async () => {
    edits.c2 = JSON.stringify({ version: 1, crop: { x: 0, y: 0, w: 50, h: 60 }, items: [rect] });
    await start();
    await click("btn-all");
    expect(byId("strip").classList.contains("expanded")).toBe(true);
    document.querySelector<HTMLElement>('[data-id="c2"] .shot-open')!.click();
    await settle();
    expect(current()).toBe("c2");
    expect(byId("strip").classList.contains("expanded")).toBe(false);
    expect(byId("status").textContent).toBe("50 × 60");
    const loads = called("load_image").length;
    document.querySelector<HTMLElement>('[data-id="c2"] .shot-open')!.click();
    await settle();
    expect(called("load_image"), "already open").toHaveLength(loads);
  });

  it("that are overtaken by the next one don't show", async () => {
    await start();
    const finish: ((v: unknown) => void)[] = [];
    on("load_image", ({ id }) => (id === "c1" ? imageBytes(400, 200) : new Promise((resolve, reject) => finish.push(id === "c2" ? resolve : reject))));
    const open = (id: string) => document.querySelector<HTMLElement>(`[data-id="${id}"] .shot-open`)!.click();
    open("c2");
    await settle();
    captures.push(capture("c0"));
    await emit("capture:new", { capture: capture("c9"), open: true });
    open("c1");
    await settle();
    expect(current()).toBe("c1");
    finish[0]!(imageBytes(10, 10));
    finish[1]!("too late");
    await settle();
    expect(current()).toBe("c1");
    expect(toasts()).toEqual([]);
  });

  it("that are gone leave the window", async () => {
    await start();
    on("load_image", ({ id }) => (id === "c2" ? Promise.reject(GONE) : id === "c1" ? Promise.reject("damaged") : imageBytes(400, 200)));
    document.querySelector<HTMLElement>('[data-id="c2"] .shot-open')!.click();
    await settle();
    expect(shots()).toEqual(["c3", "c1"]);
    document.querySelector<HTMLElement>('[data-id="c1"] .shot-open')!.click();
    await settle();
    expect(shots()).toEqual(["c3", "c1"]);
    expect(current()).toBe("c3");
    expect(toasts()).toEqual([`Couldn't open the capture: ${GONE}`, "Couldn't open the capture: damaged"]);
  });

  it("are deleted, and the next one opens", async () => {
    await start();
    const remove = async (id: string) => {
      document.querySelector<HTMLElement>(`[data-id="${id}"] .shot-delete`)!.click();
      await settle();
    };
    await remove("c2");
    expect([shots(), current()]).toEqual([["c3", "c1"], "c3"]);
    await remove("c3");
    expect([shots(), current()]).toEqual([["c1"], "c1"]);
    expect(toasts()).toEqual(["Moved to the Recycle Bin", "Moved to the Recycle Bin"]);
    fail("delete_capture", GONE);
    on("load_image", () => imageBytes(400, 200));
    await remove("c1");
    expect(shots()).toEqual([]);
    expect(byId("empty").hidden).toBe(false);
  });

  it("come back when Windows can't delete them", async () => {
    await start();
    fail("delete_capture", "in use");
    document.querySelector<HTMLElement>('[data-id="c2"] .shot-delete')!.click();
    await settle();
    expect(shots()).toEqual(["c3", "c2", "c1"]);
    expect(toasts()).toEqual(["in use"]);
  });

  it("come back with the last edits", async () => {
    await start();
    await key({ key: "r" });
    await drag(100, 100, 150, 150);
    fail("delete_capture", "no Recycle Bin");
    document.querySelector<HTMLElement>('[data-id="c3"] .shot-delete')!.click();
    await settle();
    expect(called("save_edits")).toHaveLength(0);
    await pause();
    expect(called("save_edits").map((c) => (c.args as { id: string }).id)).toEqual(["c3"]);
  });
});

describe("a capture that is kept", () => {
  const keep = async (id: string) => {
    document.querySelector<HTMLElement>(`[data-id="${id}"] .shot-keep`)!.click();
    await settle();
  };
  const isKept = (id: string) => document.querySelector(`[data-id="${id}"] .shot-keep`)!.getAttribute("aria-pressed");

  it("is marked, and let go again", async () => {
    await start();
    await keep("c2");
    expect(isKept("c2")).toBe("true");
    await keep("c2");
    expect(isKept("c2")).toBe("false");
    expect(called("keep_capture").map((c) => c.args)).toEqual([{ id: "c2", keep: true }, { id: "c2", keep: false }]);
    expect(current(), "it isn't opened").toBe("c3");
  });

  it("isn't marked when that can't be saved", async () => {
    await start();
    fail("keep_capture");
    await keep("c2");
    expect([isKept("c2"), toasts()]).toEqual(["false", ["Couldn't change whether it is kept: disk full"]]);
  });

  it("stays, also when it is kept while others are already being deleted", async () => {
    await start();
    on("old_captures", () => ["c1", "c2"]);
    let goOn = () => {};
    on("delete_capture", () => new Promise<void>((resolve) => (goOn = resolve)));
    await pause(60 * 60 * 1000);
    await keep("c2");
    goOn();
    await settle();
    expect(shots()).toEqual(["c3", "c2"]);
    expect(called("delete_capture")).toHaveLength(1);
  });
});

describe("old captures", () => {
  const HOUR = 60 * 60 * 1000;
  const deleted = () => called("delete_capture").map((c) => (c.args as { id: string }).id);
  const open = (id: string) => document.querySelector<HTMLElement>(`[data-id="${id}"] .shot-open`)!.click();
  const setAutoDelete = async (autoDelete: boolean) => {
    on("save_settings", ({ settings: wanted }) => ({ settings: wanted, unavailableShortcuts: [], printScreenTaken: false }));
    const input = document.querySelector<HTMLInputElement>('[data-setting="autoDelete"]')!;
    if (input.checked !== autoDelete) input.click();
    await settle();
  };
  /** Has each deletion wait. Returns what lets the next one go on. */
  const holdDeletions = () => {
    const waiting: (() => void)[] = [];
    on("delete_capture", () => new Promise<void>((resolve) => waiting.push(resolve)));
    return async () => {
      waiting.shift()!();
      await settle();
    };
  };

  it("go to the Recycle Bin at the start, also those that aren't loaded yet, and every hour", async () => {
    on("old_captures", () => ["c0", "c1"]);
    await start();
    expect(deleted()).toEqual(["c0", "c1"]);
    expect([shots(), current()]).toEqual([["c3", "c2"], "c3"]);
    expect(byId("status").textContent).toBe("Moved 2 old captures to the Recycle Bin");
    expect(toasts()).toEqual([]);

    on("old_captures", () => ["c2"]);
    await pause(HOUR - 1000);
    expect(deleted()).toHaveLength(2);
    await pause(1000);
    expect(deleted()).toEqual(["c0", "c1", "c2"]);
    expect(byId("status").textContent).toBe("Moved 1 old capture to the Recycle Bin");
  });

  it("stay when the user wants to keep them", async () => {
    on("old_captures", () => ["c1", "c2"]);
    await start({ settings: { autoDelete: false } });
    await pause(HOUR);
    expect(called("old_captures")).toHaveLength(0);
    // Turned on by mistake, it can be turned off again.
    await setAutoDelete(true);
    expect(deleted()).toEqual([]);
    const goOn = holdDeletions();
    await pause(HOUR);
    expect(deleted()).toEqual(["c1"]);
    await setAutoDelete(false);
    await goOn();
    expect([deleted(), shots()]).toEqual([["c1"], ["c3", "c2"]]);
  });

  it("stay while they are open or about to be", async () => {
    on("old_captures", () => ["c1", "c2", "c3"]);
    const goOn = holdDeletions();
    await start();
    expect(deleted()).toEqual(["c1"]);
    let load = (_: ArrayBuffer) => {};
    on("load_image", () => new Promise<ArrayBuffer>((resolve) => (load = resolve)));
    open("c2");
    await settle();
    await goOn();
    expect([deleted(), current()], "c2 is loading, and c3 is still open").toEqual([["c1"], "c3"]);
    load(imageBytes(400, 200));
    await settle();
    expect(current()).toBe("c2");
    on("old_captures", () => ["c2", "c3"]);
    await pause(HOUR);
    await goOn();
    expect([deleted(), shots()]).toEqual([["c1", "c3"], ["c2"]]);
  });

  it("stay while something drawn on them isn't saved, or a file is being made", async () => {
    await start();
    fail("save_edits");
    await key({ key: "r" });
    await drag(100, 100, 150, 150);
    open("c2");
    await settle();
    on("old_captures", () => ["c3"]);
    await pause(HOUR);
    expect([current(), deleted()]).toEqual(["c2", []]);

    on("save_edits", () => undefined);
    await pause(5000);
    let copied = () => {};
    on("copy_image", () => new Promise<void>((resolve) => (copied = resolve)));
    await click("btn-copy");
    await pause(HOUR);
    expect(deleted()).toEqual([]);
    copied();
    await pause(HOUR);
    expect(deleted()).toEqual(["c3"]);
  });

  it("come back when Windows can't delete them, and don't hold up the others", async () => {
    on("old_captures", () => ["c1", "c2"]);
    fail("delete_capture", "no Recycle Bin");
    await start();
    expect([deleted(), shots(), toasts()]).toEqual([["c1"], ["c3", "c2", "c1"], []]);
    expect(called("log_frontend")[0]!.args).toEqual({ level: "warn", message: "couldn't delete old captures: no Recycle Bin" });
    on("delete_capture", () => undefined);
    await pause(HOUR);
    expect([deleted(), shots()]).toEqual([["c1", "c2"], ["c3", "c1"]]);
  });

  it("don't show up when Windows can't delete them and they weren't loaded yet", async () => {
    on("old_captures", () => ["c0"]);
    fail("delete_capture", "no Recycle Bin");
    await start();
    expect([deleted(), shots(), toasts()]).toEqual([["c0"], ["c3", "c2", "c1"], []]);
  });

  it("don't come back by scrolling while they are deleted", async () => {
    on("old_captures", () => ["c1"]);
    captures = [capture("c3"), capture("c2"), capture("c1"), ...Array.from({ length: 57 }, (_, i) => capture(`b${99 - i}`))];
    Object.defineProperty(byId("shots"), "clientWidth", { get: () => 500 });
    on("list_captures", () => [capture("c1")]);
    const goOn = holdDeletions();
    await start();
    expect(shots()).toContain("c1");
    on("list_captures", () => []);
    await goOn();
    expect(shots()).not.toContain("c1");
    expect(shots()).toHaveLength(59);
  });

  it("are looked for again after that failed", async () => {
    fail("old_captures", "no folder");
    await start();
    on("old_captures", () => ["c1"]);
    await pause(HOUR);
    expect(deleted()).toEqual(["c1"]);
  });
});

describe("a new version", () => {
  const HOUR = 60 * 60 * 1000;
  const shown = () => [byId("btn-settings").classList.contains("attention"), !byId("update").hidden];
  const setCheckUpdates = async (checkUpdates: boolean) => {
    on("save_settings", ({ settings: wanted }) => ({ settings: wanted, unavailableShortcuts: [], printScreenTaken: false }));
    const input = document.querySelector<HTMLInputElement>('[data-setting="checkUpdates"]')!;
    if (input.checked !== checkUpdates) input.click();
    await settle();
  };

  it("is looked for at the start and every hour, and told once", async () => {
    await start();
    await emit("app:shown");
    expect([called("check_for_update").length, shown(), toasts()]).toEqual([1, [false, false], []]);
    expect(byId("btn-settings").title).toBe("Settings (Ctrl+,)");
    on("check_for_update", () => ({ version: "1.3.0", isNew: true }));
    await pause(HOUR);
    expect([called("check_for_update").length, shown(), toasts()]).toEqual([2, [true, true], ["Snapter 1.3.0 is available."]]);
    expect(byId("btn-settings").title).toBe("Settings (Ctrl+,): Snapter 1.3.0 is available");
    document.querySelector<HTMLElement>(".toast-action")!.click();
    await pause(HOUR - 1000);
    expect(called("open_download_page")).toHaveLength(1);

    on("check_for_update", () => ({ version: "1.3.0", isNew: false }));
    await pause(1000);
    expect([called("check_for_update").length, shown(), toasts()]).toEqual([3, [true, true], []]);
  });

  it("is only marked when it was known before", async () => {
    on("check_for_update", () => ({ version: "1.3.0", isNew: false }));
    await start();
    await emit("app:shown");
    expect([shown(), toasts()]).toEqual([[true, true], []]);
  });

  it("is told when the window shows, if that was in the tray", async () => {
    on("check_for_update", () => ({ version: "1.3.0", isNew: true }));
    await start();
    await pause(HOUR / 2);
    // A newer one came out while the app was in the tray for days.
    on("check_for_update", () => ({ version: "1.4.0", isNew: true }));
    await pause(HOUR / 2);
    expect([shown(), toasts()]).toEqual([[true, true], []]);
    await emit("app:shown");
    await emit("app:shown");
    expect(toasts()).toEqual(["Snapter 1.4.0 is available."]);

    await emit("app:hidden");
    on("check_for_update", () => ({ version: "1.5.0", isNew: true }));
    await pause(HOUR);
    expect(toasts()).toEqual([]);
    await emit("app:shown");
    expect(toasts()).toEqual(["Snapter 1.5.0 is available."]);
  });

  it("isn't told once the user has turned that off", async () => {
    on("check_for_update", () => ({ version: "1.3.0", isNew: true }));
    await start();
    await setCheckUpdates(false);
    await emit("app:shown");
    expect([shown(), toasts()]).toEqual([[false, false], []]);
  });

  it("isn't looked for when the user turned that off", async () => {
    on("check_for_update", () => ({ version: "1.3.0", isNew: true }));
    await start({ settings: { checkUpdates: false } });
    await pause(HOUR);
    expect([called("check_for_update").length, shown()]).toEqual([0, [false, false]]);
    await setCheckUpdates(true);
    expect([called("check_for_update").length, shown()]).toEqual([1, [true, true]]);
    await setCheckUpdates(false);
    expect([called("check_for_update").length, shown()]).toEqual([1, [false, false]]);
  });

  it("isn't shown when that is turned off while it is looked for", async () => {
    let answer = (_: unknown) => {};
    on("check_for_update", () => new Promise((resolve) => (answer = resolve)));
    await start();
    await setCheckUpdates(false);
    answer({ version: "1.3.0", isNew: true });
    await emit("app:shown");
    expect([shown(), toasts()]).toEqual([[false, false], []]);
  });

  it("is looked for again after that failed", async () => {
    fail("check_for_update", "no state");
    await start();
    expect([shown(), toasts()]).toEqual([[false, false], []]);
    expect(called("log_frontend")[0]!.args).toEqual({ level: "warn", message: "couldn't check for a new version: no state" });
    on("check_for_update", () => ({ version: "1.3.0", isNew: false }));
    await pause(HOUR);
    expect(shown()).toEqual([true, true]);
  });
});

describe("edits", () => {
  const draw = async () => {
    await key({ key: "r" });
    await drag(100, 100, 150, 150);
  };

  it("are saved after a moment, with a new preview", async () => {
    await start();
    await draw();
    expect(called("save_edits")).toHaveLength(0);
    await pause();
    const saved = called("save_edits");
    expect(saved).toHaveLength(1);
    expect(JSON.parse((saved[0]!.args as { json: string }).json).items).toHaveLength(1);
    expect(called("save_thumb")[0]!.headers["x-id"]).toBe("c3");
    expect(called("save_tools"), "the tool's style is as it was").toHaveLength(0);
  });

  it("are saved without a preview that can't be drawn", async () => {
    await start();
    await draw();
    vi.stubGlobal("OffscreenCanvas", class { getContext = () => { throw new Error("no memory"); }; });
    await pause();
    expect(called("save_edits")).toHaveLength(1);
    expect(called("save_thumb")).toHaveLength(0);
    expect(called("log_frontend")[0]!.args).toEqual({ level: "warn", message: "no new preview: no memory" });
  });

  it("are tried again, and are there when the capture is opened again", async () => {
    await start();
    fail("save_edits");
    await draw();
    await pause();
    expect(toasts()).toEqual(["Couldn't save your changes, trying again: disk full"]);
    document.querySelector<HTMLElement>('[data-id="c2"] .shot-open')!.click();
    await settle();
    document.querySelector<HTMLElement>('[data-id="c3"] .shot-open')!.click();
    await settle();
    await key({ key: "a", ctrlKey: true });
    expect(byId("panel-title").textContent, "the unsaved box").toBe("Box");
    fail("save_edits", GONE);
    await pause(5000);
    expect(toasts()).toHaveLength(1);
  });

  it("are waited for before quitting, unless they can't be saved", async () => {
    await start();
    fail("save_edits");
    await draw();
    await emit("app:quit-requested");
    expect(called("quit_app")).toHaveLength(0);
    expect(called("show_window")).toHaveLength(1);
    const button = byId("toasts").querySelector<HTMLElement>(".toast-action")!;
    expect(button.textContent).toBe("Quit anyway");
    button.click();
    expect(called("quit_app")).toHaveLength(1);
    on("save_edits", () => undefined);
    await emit("app:quit-requested");
    expect(called("quit_app")).toHaveLength(2);
    expect(called("save_tools").length).toBeGreaterThan(0);
  });
});

describe("quitting while a file is being saved", () => {
  /** Starts to save, and returns how to end that. */
  const saving = async () => {
    let done = (_: string | null) => {};
    let failed = (_: string) => {};
    on("save_image", () => new Promise((resolve, reject) => ([done, failed] = [resolve, reject])));
    await click("btn-save");
    return { done, failed };
  };

  it("waits for the file, and saves what was drawn meanwhile", async () => {
    await start();
    const { done } = await saving();
    await emit("app:quit-requested");
    expect(called("quit_app")).toHaveLength(0);
    expect(called("show_window")).toHaveLength(1);
    expect(toasts()).toEqual(["Snapter quits when your file is ready."]);
    await key({ key: "r" });
    await drag(100, 100, 150, 150);
    done("shot.png");
    await settle();
    expect(called("save_edits")).toHaveLength(1);
    expect(called("quit_app")).toHaveLength(1);
  });

  it("stays open when that fails, and quits at once when told to", async () => {
    await start();
    const first = await saving();
    await emit("app:quit-requested");
    first.failed("disk full");
    await settle();
    expect(toasts()).toContain("Couldn't save: disk full");
    expect(called("quit_app")).toHaveLength(0);
    await saving();
    await emit("app:quit-requested");
    [...byId("toasts").querySelectorAll<HTMLElement>(".toast-action")].at(-1)!.click();
    expect(called("quit_app")).toHaveLength(1);
  });

  it("waits for a recording and for the clipboard, too", async () => {
    captures = [capture("r4", { duration: 10_000 }), capture("c3")];
    await start();
    for (const command of ["save_recording", "copy_recording"]) {
      let done = (_: null) => {};
      on(command, () => new Promise((resolve) => (done = resolve)));
      await click(command === "save_recording" ? "btn-save" : "btn-copy");
      const before = called("quit_app").length;
      await emit("app:quit-requested");
      expect(called("quit_app"), command).toHaveLength(before);
      done(null);
      await settle();
      expect(called("quit_app"), command).toHaveLength(before + 1);
    }
  });
});

describe("results", () => {
  it("are copied and saved, or say why not", async () => {
    await start();
    await key({ key: "c", ctrlKey: true });
    expect(byId("status").textContent).toBe("Copied to the clipboard");
    await key({ key: "r" });
    expect(byId("status").textContent, "stays for a moment").toBe("Copied to the clipboard");
    fail("copy_image", "clipboard in use");
    await click("btn-copy");
    on("save_image", () => null);
    await click("btn-save");
    expect(toasts(), "the dialog was closed").toEqual(["Couldn't copy: clipboard in use"]);
    on("save_image", () => "shot.png");
    await key({ key: "s", ctrlKey: true });
    byId("toasts").querySelector<HTMLElement>(".toast-action")!.click();
    expect(called("show_saved_file")).toHaveLength(1);
    fail("save_image");
    await click("btn-save");
    expect(toasts()).toContain("Couldn't save: disk full");
  });

  it("say which capture is open, for AI agents", async () => {
    const opened = () => called("capture_opened").map((c) => (c.args as { id: string | null }).id);
    await start();
    expect(opened()).toEqual(["c3"]);
    const before = rust.calls.map((c) => c.command);
    expect(before.indexOf("capture_opened"), "an agent may ask as soon as it is ready").toBeLessThan(before.indexOf("app_ready"));
    document.querySelector<HTMLElement>('[data-id="c2"] .shot-open')!.click();
    await settle();
    captures.length = 0;
    for (const id of ["c2", "c1", "c3"]) {
      document.querySelector<HTMLElement>(`[data-id="${id}"] .shot-delete`)!.click();
      await settle();
    }
    expect(opened()).toEqual(["c3", "c2", null, "c1", null, "c3", null]);
  });

  it("go to an AI agent, from the open capture or another one", async () => {
    edits.c1 = JSON.stringify({ version: 1, crop: null, items: [rect, picture] });
    await start();
    await emit("agent:draw", { request: 7, id: "c3" });
    expect(called("load_image")).toHaveLength(1);
    await emit("agent:draw", { request: 8, id: "c1" });
    expect(called("load_image")[1]!.args).toEqual({ id: "c1", peek: true });
    expect(called("drawn").map((c) => c.headers["x-id"])).toEqual(["7", "8"]);
    expect(current()).toBe("c3");
  });

  it("don't go to an AI agent when something the user hid may be missing", async () => {
    edits.c1 = JSON.stringify({ version: 1, crop: null, items: [rect, { ...rect, id: 2, type: "pixelate" }] });
    await start();
    await emit("agent:draw", { request: 9, id: "c1" });
    expect(called("drawn")).toHaveLength(0);
    expect(called("not_drawn")[0]!.args).toMatchObject({ request: 9, error: expect.stringContaining("may show what they hid") });
  });

  it("don't go to an AI agent from the open capture either, until it is edited", async () => {
    edits.c3 = JSON.stringify({ version: 1, crop: null, items: [rect, { ...rect, id: 2, type: "pixelate" }] });
    await start();
    expect(current()).toBe("c3");
    await emit("agent:draw", { request: 11, id: "c3" });
    expect(called("drawn")).toHaveLength(0);
    expect(called("not_drawn")[0]!.args).toMatchObject({ request: 11, error: expect.stringContaining("may show what they hid") });
    // From now on, what the user sees is what is saved.
    await key({ key: "b" });
    await drag(100, 100, 150, 150);
    await emit("agent:draw", { request: 12, id: "c3" });
    expect(called("drawn").map((c) => c.headers["x-id"])).toEqual(["12"]);
    // Another one isn't held back for it.
    document.querySelector<HTMLElement>('[data-id="c2"] .shot-open')!.click();
    await settle();
    await emit("agent:draw", { request: 13, id: "c2" });
    expect(called("drawn")).toHaveLength(2);
  });

  it("go to an AI agent with edits that couldn't be saved", async () => {
    await start();
    fail("save_edits");
    await key({ key: "r" });
    await drag(100, 100, 150, 150);
    document.querySelector<HTMLElement>('[data-id="c2"] .shot-open')!.click();
    await settle();
    edits.c3 = "{ damaged";
    await emit("agent:draw", { request: 10, id: "c3" });
    expect(called("drawn")).toHaveLength(1);
  });
});

describe("pictures", () => {
  const file = (type = "image/png") => new File(["x"], "a", { type });
  const send = async (type: "paste" | "drop", files: File[] | null, target: EventTarget = document.body) => {
    const e = new Event(type, { bubbles: true, cancelable: true });
    Object.defineProperty(e, type === "paste" ? "clipboardData" : "dataTransfer", { value: files && { files } });
    target.dispatchEvent(e);
    await settle();
    return e;
  };
  beforeEach(() => {
    on("import_image", () => capture("c7"));
    on("add_picture", () => "picture-1.png");
    on("new_canvas", () => capture("c8", { canvas: true }));
  });

  it("become a capture when no canvas is open", async () => {
    await start();
    await send("paste", null);
    await send("paste", [file("text/plain")]);
    await send("paste", [file()], byId("text-box"));
    await send("drop", null);
    expect(called("import_image")).toHaveLength(0);
    await send("paste", [file("text/plain"), file()]);
    expect(called("import_image")[0]!.headers).toMatchObject({ "x-width": "40", "x-height": "30" });
    expect(current()).toBe("c7");
  });

  it("go onto a canvas that is open", async () => {
    await start();
    await click("btn-canvas");
    expect([current(), tool()]).toEqual(["c8", "select"]);
    expect(byId("info-title").textContent).toBe("Canvas");
    await send("drop", [file()]);
    expect(called("add_picture")[0]!.headers["x-id"]).toBe("c8");
    expect(byId("panel-title").textContent).toBe("Picture");
    expect(hidden("field-size", "field-color", "field-shadow")).toEqual([true, true, false]);
    // Under all captures the canvas can't be seen.
    await click("btn-all");
    await send("paste", [file()]);
    expect(called("import_image")).toHaveLength(1);
  });

  it("all become captures when several come at once, and the last one opens", async () => {
    await start();
    let next = 10;
    on("import_image", () => capture(`d${next++}`));
    await send("drop", [file(), file("text/plain"), file(), file()]);
    expect(shots()).toEqual(["d12", "d11", "d10", "c3", "c2", "c1"]);
    expect(current()).toBe("d12");
    expect(called("load_image").map((c) => (c.args as { id: string }).id), "only that one").toEqual(["c3", "d12"]);
    vi.mocked(createImageBitmap).mockResolvedValueOnce(await createImageBitmap(file())).mockRejectedValueOnce(new DOMException("bad"));
    await send("paste", [file(), file()]);
    expect([current(), toasts()]).toEqual(["d13", ["This file isn't a picture Snapter can read."]]);
  });

  it("all go onto the canvas when several come at once, until it is left", async () => {
    await start();
    await click("btn-canvas");
    let number = 1;
    on("add_picture", () => `picture-${number++}.png`);
    await send("drop", [file(), file(), file()]);
    await settle();
    await pause();
    const saved = JSON.parse((called("save_edits").at(-1)!.args as { json: string }).json) as { items: { file: string; x: number }[] };
    expect(saved.items.map((i) => i.file)).toEqual(["picture-1.png", "picture-2.png", "picture-3.png"]);
    expect(new Set(saved.items.map((i) => i.x)).size, "none covers another").toBe(3);

    let added = (_: string) => {};
    on("add_picture", () => new Promise((resolve) => (added = resolve)));
    await send("drop", [file(), file()]);
    document.querySelector<HTMLElement>('[data-id="c3"] .shot-open')!.click();
    await settle();
    added("picture-4.png");
    await settle();
    expect(called("add_picture")).toHaveLength(4);
    expect(toasts()).toEqual(["Not all pictures are on the canvas: another capture was opened meanwhile."]);
  });

  it("stay off a canvas that was left meanwhile", async () => {
    await start();
    await click("btn-canvas");
    let added = (_: string) => {};
    on("add_picture", () => new Promise((resolve) => (added = resolve)));
    await send("paste", [file()]);
    document.querySelector<HTMLElement>('[data-id="c3"] .shot-open')!.click();
    await settle();
    added("picture-1.png");
    await settle();
    expect(byId("panel-info").hidden, "nothing is selected").toBe(false);
    const made = await vi.mocked(createImageBitmap).mock.results.at(-1)!.value;
    expect(made.close).toHaveBeenCalled();
    await pause();
    expect(called("save_edits")).toHaveLength(0);
  });

  it("that can't be read or kept say so", async () => {
    await start();
    vi.mocked(createImageBitmap).mockRejectedValueOnce(new DOMException("bad"));
    await send("paste", [file()]);
    fail("import_image");
    await send("paste", [file()]);
    await click("btn-canvas");
    fail("add_picture", "too many");
    await send("paste", [file()]);
    expect(toasts()).toEqual(["This file isn't a picture Snapter can read.", "disk full", "too many"]);
    fail("new_canvas");
    await click("btn-canvas");
    expect(toasts()).toContain("Couldn't make a canvas: disk full");
  });

  it("of a canvas that can't be loaded don't keep the rest from showing", async () => {
    edits.c3 = JSON.stringify({ version: 1, crop: null, items: [rect, picture] });
    fail("load_picture", "gone");
    await start();
    expect(current()).toBe("c3");
    expect(toasts()).toEqual(["A picture on this canvas couldn't be loaded."]);
    expect(called("log_frontend")).toHaveLength(1);
  });

  it("come from the menu, too", async () => {
    await start();
    const read = vi.fn();
    vi.stubGlobal("navigator", { clipboard: { read } });
    read.mockResolvedValueOnce([{ types: ["text/plain"] }, { types: ["text/html", "image/png"], getType: async () => file() }]);
    await click("menu-paste");
    expect(called("import_image")).toHaveLength(1);
    read.mockResolvedValueOnce([{ types: ["text/plain"] }]);
    await click("menu-paste");
    read.mockRejectedValueOnce(new Error("not allowed"));
    await click("menu-paste");
    expect(toasts()).toEqual(["There is no picture on the clipboard.", "Press Ctrl+V to paste the picture."]);
  });

  describe("and what is selected", () => {
    /** Counts what is copied, as the system does. */
    let count: number;
    const items = async () => {
      await pause();
      return (JSON.parse((called("save_edits").at(-1)!.args as { json: string }).json) as { items: Item[] }).items;
    };
    const copy = () => key({ key: "c", ctrlKey: true });
    const show = async (id: string) => {
      document.querySelector<HTMLElement>(`[data-id="${id}"] .shot-open`)!.click();
      await settle();
    };
    beforeEach(() => {
      count = 5;
      on("copy_image", () => ++count);
      on("clipboard_count", () => count);
      edits.c3 = JSON.stringify({ version: 1, crop: null, items: [rect] });
    });

    it("are both copied, and what was selected is pasted", async () => {
      await start();
      await drag(40, 40, 40, 40);
      await copy();
      expect(called("copy_image"), "other apps get the picture").toHaveLength(1);
      await send("paste", [file()]);
      await send("paste", [file()]);
      expect(await items()).toEqual([rect, { ...rect, id: 2, x: 36, y: 36 }, { ...rect, id: 3, x: 52, y: 52 }]);
      expect(called("import_image")).toHaveLength(0);
      expect(byId("panel-title").textContent).toBe("Box");
    });

    it("don't hide a picture that was copied since, in any app", async () => {
      await start();
      await drag(40, 40, 40, 40);
      await copy();
      count++;
      await send("paste", [file()]);
      expect(called("import_image")).toHaveLength(1);
    });

    it("are only the picture with nothing selected, or from the button", async () => {
      await start();
      await copy();
      await send("paste", [file()]);
      expect(called("import_image")).toHaveLength(1);
      await show("c3");
      await drag(40, 40, 40, 40);
      await copy();
      await click("btn-copy");
      await send("paste", [file()]);
      expect(called("import_image")).toHaveLength(2);
      expect(called("save_edits")).toHaveLength(0);
    });

    it("are the picture on another capture, and what was selected back on the first", async () => {
      await start();
      await drag(40, 40, 40, 40);
      await copy();
      await show("c1");
      await send("paste", [file()]);
      expect(called("add_picture"), "onto the canvas").toHaveLength(1);
      await show("c3");
      await click("btn-all");
      await send("paste", [file()]);
      expect(called("import_image"), "it is out of sight").toHaveLength(1);
      await show("c3");
      await send("paste", [file()]);
      expect(await items()).toHaveLength(2);
    });

    it("wait for the copy, and are the clipboard's when it fails", async () => {
      await start();
      await drag(40, 40, 40, 40);
      let copied = (_: number) => {};
      on("copy_image", () => new Promise((resolve) => (copied = resolve)));
      await copy();
      await send("paste", [file()]);
      expect(called("clipboard_count"), "it would still be the old one").toHaveLength(0);
      copied(count);
      expect(await items()).toHaveLength(2);
      await copy();
      await send("paste", [file()]);
      await show("c2");
      copied(count);
      await pause();
      const saved = called("save_edits").map((c) => (c.args as { id: string }).id);
      expect(saved, "nothing on the one that was opened meanwhile").not.toContain("c2");
      await show("c3");
      await drag(40, 40, 40, 40);
      fail("copy_image", "clipboard in use");
      await copy();
      expect(called("import_image")).toHaveLength(0);
      await send("paste", [file()]);
      expect(called("import_image")).toHaveLength(1);
      expect(toasts()).toEqual(["Couldn't copy: clipboard in use"]);
    });
  });

  it("come from a file", async () => {
    await start();
    const input = byId<HTMLInputElement>("file");
    const opened = vi.spyOn(input, "click").mockImplementation(() => undefined);
    for (const id of ["btn-empty-open", "menu-open"]) await click(id);
    await key({ key: "o", ctrlKey: true });
    expect(opened).toHaveBeenCalledTimes(3);
    const choose = async (files: File[] | null) => {
      Object.defineProperty(input, "files", { value: files, configurable: true });
      input.dispatchEvent(new Event("change"));
      await settle();
    };
    await choose(null);
    await choose([]);
    expect(called("import_image")).toHaveLength(0);
    await choose([file()]);
    expect(called("import_image")).toHaveLength(1);
    expect(input.multiple).toBe(true);
    await choose([file(), file()]);
    expect(called("import_image")).toHaveLength(3);
  });
});

describe("the toolbar and the menus", () => {
  it("start a capture", async () => {
    await start();
    await click("btn-capture");
    await click("btn-empty-capture");
    const menu = byId("capture-menu");
    menu.dispatchEvent(new Event("beforetoggle"));
    expect(menu.style.top).toBe("4px");
    menu.click();
    expect(menu.hidePopover).not.toHaveBeenCalled();
    menu.querySelector<HTMLElement>('[data-mode="screen"] span')!.click();
    menu.querySelector<HTMLElement>('[data-delay="5"]')!.click();
    on("new_canvas", () => capture("c8", { canvas: true }));
    await click("menu-canvas");
    expect(current()).toBe("c8");
    expect(called("capture").map((c) => c.args)).toEqual([
      { mode: "area", delaySeconds: 0 },
      { mode: "area", delaySeconds: 0 },
      { mode: "screen", delaySeconds: 0 },
      { mode: "area", delaySeconds: 5 },
    ]);
  });

  it("pick a tool, and show what it draws", async () => {
    await start();
    byId("tools").click();
    const pick = (name: string) => byId("tools").querySelector<HTMLElement>(`[data-tool="${name}"] span`)!.click();
    const shown = () => hidden("field-color", "field-size", "field-line-style", "field-fill", "field-shadow", "field-item");
    pick("rect");
    expect([tool(), byId("panel-title").textContent, byId("size-label").textContent]).toEqual(["rect", "Box", "Line width"]);
    expect(shown()).toEqual([false, false, false, false, false, true]);
    pick("blur");
    expect(shown()).toEqual([true, false, true, false, true, true]);
    const fills = () => [...byId("fill").querySelectorAll<HTMLElement>("button")].filter((b) => !b.hidden).map((b) => b.textContent);
    expect([byId("fill-label").textContent, ...fills()]).toEqual(["Hide with", "Blur", "Solid"]);
    byId("fill").querySelector<HTMLElement>('[data-value="solid"]')!.click();
    expect(shown(), "a black box has no strength").toEqual([true, true, true, false, true, true]);
    pick("rect");
    expect([byId("fill-label").textContent, ...fills()]).toEqual(["Fill", "None", "Light", "Solid"]);
    expect(shown()).toEqual([false, false, false, false, false, true]);
    pick("text");
    expect(byId("fill-label").textContent).toBe("Background");
    expect(byId("fill").querySelector<HTMLElement>('[data-value="tint"]')!.hidden).toBe(true);
    pick("select");
    expect(hidden("panel-info", "panel-style")).toEqual([false, true]);
    expect(byId("info-title").textContent).toBe("Capture");
    pick("crop");
    expect(hidden("panel-info", "panel-style", "crop-bar")).toEqual([true, false, false]);
    expect(byId("crop-size").textContent).toBe("400 × 200");
    await click("btn-crop-reset");
    await click("btn-crop-cancel");
    expect(byId("crop-bar").hidden).toBe(true);
    pick("crop");
    await click("btn-crop-apply");
    expect(tool()).toBe("select");
  });

  it("change color, size, fill, shadow and line style", async () => {
    await start();
    await key({ key: "r" });
    byId("swatches").click();
    byId("swatches").querySelector<HTMLElement>('[data-color="#2fa84f"]')!.click();
    expect(selected("swatches")!.title).toBe("Green");
    const custom = byId("swatches").querySelector<HTMLElement>(".custom")!;
    expect(custom.classList.contains("on")).toBe(false);
    const picker = byId<HTMLInputElement>("color-picker");
    picker.showPicker = vi.fn();
    custom.click();
    expect(picker.showPicker).toHaveBeenCalledOnce();
    picker.value = "#123456";
    picker.dispatchEvent(new Event("input"));
    expect(custom.classList.contains("on")).toBe(true);
    expect(selected("swatches")).toBeNull();
    const size = byId<HTMLInputElement>("size");
    size.value = "12";
    size.dispatchEvent(new Event("input"));
    expect(byId("size-value").textContent).toBe("12");
    const shadow = byId<HTMLInputElement>("shadow");
    shadow.checked = false;
    shadow.dispatchEvent(new Event("change"));
    const lineButton = byId<HTMLButtonElement>("line-style");
    expect(lineButton.disabled).toBe(false);
    byId("fill").querySelector<HTMLElement>('[data-value="solid"]')!.click();
    expect(lineButton.disabled, "a solid box has no outline").toBe(true);
    byId("line-styles").querySelector<HTMLElement>('[data-value="dash"]')!.click();
    expect(lineButton.title).toBe("Dashed");
    await pause();
    const tools = called("save_tools");
    expect(tools).toHaveLength(1);
    expect((tools[0]!.args as { tools: { rect: object } }).tools.rect).toEqual({ color: "#123456", size: 12, fill: "solid", shadow: false, lineStyle: "dash" });
  });

  it("open the line styles below their button, for the arrow keys", async () => {
    await start();
    const list = byId("line-styles");
    list.dispatchEvent(new Event("beforetoggle"));
    expect(list.style.top).toBe("4px");
    const toggle = (newState: string) => list.dispatchEvent(Object.assign(new Event("toggle"), { newState }));
    toggle("closed");
    expect(list.contains(document.activeElement)).toBe(false);
    toggle("open");
    const at = () => (document.activeElement as HTMLElement).dataset.value;
    expect(at()).toBe("solid");
    const press = (name: string) => key({ key: name }, document.activeElement!);
    await press("ArrowDown");
    expect(at()).toBe("dash");
    await press("ArrowUp");
    await press("ArrowUp");
    expect(at()).toBe("dash-dot-dot");
    expect((await press("Home")).defaultPrevented).toBe(false);
  });

  it("don't end a text when the panel is pressed, except its inputs", async () => {
    await start();
    const press = (id: string) => {
      const e = new PointerEvent("pointerdown", { bubbles: true, cancelable: true });
      byId(id).dispatchEvent(e);
      return e.defaultPrevented;
    };
    expect(press("swatches")).toBe(false);
    await key({ key: "t" });
    await drag(50, 50, 50, 50);
    expect(byId("text-box").hidden).toBe(false);
    expect([press("swatches"), press("size")]).toEqual([true, false]);
  });

  it("change what is selected", async () => {
    edits.c3 = JSON.stringify({ version: 1, crop: null, items: [rect, { ...rect, id: 2, type: "arrow", x1: 100, y1: 100, x2: 150, y2: 150, color: "#e5322d" }] });
    await start();
    await key({ key: "a", ctrlKey: true });
    expect(byId("panel-title").textContent).toBe("2 selected");
    expect(byId("panel-hint").textContent).toBe("Drag one of them to move them all.");
    expect(selected("swatches"), "their colors differ").toBeNull();
    expect(hidden("field-size", "field-line-style", "field-fill")).toEqual([true, false, true]);
    await click("btn-duplicate");
    await click("btn-front");
    await click("btn-back");
    await click("btn-delete-item");
    for (let i = 0; i < 4; i++) await click("btn-undo");
    expect(byId<HTMLButtonElement>("btn-undo").disabled, "each was one step").toBe(true);
    await click("btn-redo");
    await key({ key: "a", ctrlKey: true });
    expect(byId("panel-title").textContent).toBe("4 selected");
  });

  it("zoom, open the folder and show the row of captures", async () => {
    await start();
    await click("btn-zoom-in");
    expect(byId("btn-zoom").textContent).toBe("125%");
    await click("btn-zoom-out");
    await click("btn-zoom");
    await click("btn-fit");
    expect(byId("btn-zoom").textContent).toBe("100%");
    await click("btn-open-dir");
    expect(called("open_data_dir")).toHaveLength(1);
    await click("btn-row");
    expect(byId("btn-row").title).toBe("Show the row of captures");
    expect(called("save_settings")[0]!.args).toMatchObject({ settings: { showCaptures: false } });
    await click("btn-row");
    expect(byId("btn-row").title).toBe("Hide the row of captures");
  });

  it("hide and show the captures on the left, too", async () => {
    await start({ settings: { capturesPosition: "left", showCaptures: false } });
    const state = () => ({
      left: byId("app").classList.contains("captures-left"),
      shown: !byId("strip").classList.contains("collapsed"),
      expanded: byId("btn-row").getAttribute("aria-expanded"),
      title: byId("btn-row").title,
    });
    expect(state()).toEqual({ left: true, shown: false, expanded: "false", title: "Show the captures on the left" });
    await click("btn-row");
    expect(state()).toEqual({ left: true, shown: true, expanded: "true", title: "Hide the captures on the left" });
    expect(called("save_settings")[0]!.args).toMatchObject({ settings: { capturesPosition: "left", showCaptures: true } });
  });

  it("move the captures as soon as the settings say so", async () => {
    on("save_settings", ({ settings }) => ({ settings, unavailableShortcuts: [], printScreenTaken: false }));
    await start({ settings: { showCaptures: false } });
    const scroll = vi.spyOn(document.querySelector(".shot.current")!, "scrollIntoView");
    const choose = async (group: string, value: string) => {
      byId(group).querySelector<HTMLElement>(`[data-value="${value}"]`)!.click();
      await settle();
    };
    const state = () => [byId("app").classList.contains("captures-left"), byId("strip").classList.contains("collapsed")];
    expect(state()).toEqual([false, true]);
    await choose("captures-position", "bottom");
    expect(state(), "chosen again, they are shown").toEqual([false, false]);
    await choose("captures-position", "left");
    expect(state()).toEqual([true, false]);
    expect(byId("btn-row").getAttribute("aria-label")).toBe("Captures on the left");
    expect(scroll).toHaveBeenCalledTimes(2);
    await choose("theme", "dark");
    expect(scroll, "another setting leaves them where they are scrolled to").toHaveBeenCalledTimes(2);
    await choose("captures-position", "bottom");
    expect(state()).toEqual([false, false]);
  });

  it("go up and down the captures on the left, but not when all are shown", async () => {
    await start({ settings: { capturesPosition: "left" } });
    const shot = (id: string) => document.querySelector<HTMLElement>(`[data-id="${id}"] .shot-open`)!;
    const focused = () => document.activeElement?.closest<HTMLElement>(".shot")?.dataset.id;
    shot("c3").focus();
    await key({ key: "ArrowDown" }, shot("c3"));
    expect(focused()).toBe("c2");
    await click("btn-all");
    await key({ key: "ArrowDown" }, shot("c2"));
    expect(focused()).toBe("c2");
  });

  it("keep the open capture in view when all are shown, and after that", async () => {
    await start({ settings: { capturesPosition: "left" } });
    const scroll = vi.spyOn(document.querySelector(".shot.current")!, "scrollIntoView");
    await click("btn-all");
    expect(scroll).toHaveBeenCalledTimes(1);
    await click("btn-all");
    expect(scroll).toHaveBeenCalledTimes(2);
    await key({ key: "r" });
    expect(tool()).toBe("rect");
    expect(scroll, "picking a tool leaves the column where it is").toHaveBeenCalledTimes(2);
  });
});

describe("the keyboard", () => {
  it("has the usual keys with Ctrl", async () => {
    await start();
    await key({ key: "r" });
    await drag(100, 100, 150, 150);
    const undo = byId<HTMLButtonElement>("btn-undo");
    const state = () => [undo.disabled, byId<HTMLButtonElement>("btn-redo").disabled];
    await key({ key: "z", ctrlKey: true });
    expect(state()).toEqual([true, false]);
    await key({ key: "Z", ctrlKey: true, shiftKey: true });
    expect(state()).toEqual([false, true]);
    await key({ key: "z", ctrlKey: true });
    await key({ key: "y", ctrlKey: true });
    await key({ key: "d", ctrlKey: true });
    expect(state()).toEqual([false, true]);
    for (const [name, zoom] of [["+", "125%"], ["=", "156%"], ["-", "125%"], ["1", "100%"], ["+", "125%"], ["0", "100%"]] as const) {
      expect((await key({ key: name, ctrlKey: true })).defaultPrevented).toBe(true);
      expect(byId("btn-zoom").textContent, name).toBe(zoom);
    }
    on("new_canvas", () => capture("c8", { canvas: true }));
    await key({ key: "n", ctrlKey: true, repeat: true });
    expect(called("new_canvas")).toHaveLength(0);
    await key({ key: "n", ctrlKey: true });
    expect(called("new_canvas")).toHaveLength(1);
    expect((await key({ key: "q", ctrlKey: true })).defaultPrevented).toBe(false);
    expect((await key({ key: "z", ctrlKey: true, altKey: true })).defaultPrevented).toBe(false);
  });

  it("has them on a keyboard without Latin letters, too", async () => {
    await start();
    await key({ key: "к", code: "KeyR" });
    expect(tool()).toBe("rect");
    await key({ key: "с", code: "KeyC", ctrlKey: true });
    await key({ key: "ы", code: "KeyS", ctrlKey: true });
    expect([called("copy_image").length, called("save_image").length]).toEqual([1, 1]);
    // Where Z and Y change places, the letter counts.
    await key({ key: "a", code: "KeyQ" });
    expect(tool()).toBe("arrow");
  });

  it("has them with Command on a Mac, and the names that things have there", async () => {
    useMac();
    captures = [capture("c1", { canvas: true })];
    await start({ settings: { captureShortcut: "Ctrl+Shift+Digit4", recordShortcut: "Ctrl+Shift+Digit5" } });
    expect(byId("btn-capture").title).toBe("Capture an area, a window or a screen (⌃⇧4 in any app)");
    expect(byId("btn-record").title).toContain("(⌃⇧5 in any app)");
    expect(byId("btn-copy").title).toBe("Copy the picture with everything on it (⌘C)");
    await key({ key: "v" });
    expect(byId("info-hint").textContent).toMatch(/^Press ⌘V to put a picture on it/);
    expect((await key({ key: "c", ctrlKey: true })).defaultPrevented).toBe(false);
    expect(called("copy_image")).toHaveLength(0);
    expect((await key({ key: "c", metaKey: true })).defaultPrevented).toBe(true);
    expect(called("copy_image")).toHaveLength(1);
    expect((await key({ key: "r", code: "KeyR", metaKey: true })).defaultPrevented, "loads the page again").toBe(true);
    expect(document.querySelector<HTMLElement>(".shot [title^='Move']")?.title).toBe("Move to the Trash");
  });

  it("is for the picture after it was drawn on, not for what was clicked before", async () => {
    await start();
    const open = document.querySelector<HTMLElement>('[data-id="c2"] .shot-open')!;
    open.focus();
    open.click();
    await settle();
    await key({ key: "r" }, document.activeElement!);
    await drag(100, 100, 150, 150);
    expect(byId("panel-title").textContent).toBe("Box");
    await key({ key: "Delete" }, document.activeElement!);
    expect(called("delete_capture")).toHaveLength(0);
    expect(shots()).toEqual(["c3", "c2", "c1"]);
    await pause();
    expect(JSON.parse((called("save_edits").at(-1)!.args as { json: string }).json).items).toEqual([]);

    const crop = byId("tools").querySelector<HTMLElement>('[data-tool="crop"]')!;
    crop.focus();
    crop.click();
    await drag(0, 0, 100, 50);
    await key({ key: "Enter" }, document.activeElement!);
    expect(tool(), "the crop is done").toBe("select");
    await pause();
    expect(JSON.parse((called("save_edits").at(-1)!.args as { json: string }).json).crop).toMatchObject({ x: 100, y: 50 });
  });

  it("never loads the page again", async () => {
    await start();
    expect((await key({ key: "F5" })).defaultPrevented).toBe(true);
    expect((await key({ key: "r", code: "KeyR", ctrlKey: true })).defaultPrevented).toBe(true);
    expect((await key({ key: "r", code: "KeyO", ctrlKey: true })).defaultPrevented, "another layout").toBe(true);
    // The text box keeps its keys to itself.
    expect((await key({ key: "F5" }, byId("text-box"))).defaultPrevented, "typing").toBe(true);
    expect((await key({ key: "r", code: "KeyR", ctrlKey: true }, byId("text-box"))).defaultPrevented, "typing").toBe(true);
    expect((await key({ key: "a" }, byId("text-box"))).defaultPrevented, "typing").toBe(false);
  });

  it("leaves everything to the settings while they are open", async () => {
    await start();
    await key({ key: ",", ctrlKey: true });
    expect(byId<HTMLDialogElement>("settings").open).toBe(true);
    await key({ key: "r" });
    expect(tool()).toBe("arrow");
    byId<HTMLDialogElement>("settings").close();
    await click("btn-settings");
    expect(byId<HTMLDialogElement>("settings").open).toBe(true);
  });

  it("leaves everything to an open menu", async () => {
    await start();
    const find = document.querySelector.bind(document);
    const spy = vi.spyOn(document, "querySelector").mockImplementation((s: string) => (s === ":popover-open" ? byId("capture-menu") : find(s)));
    await key({ key: "r" });
    expect(tool()).toBe("arrow");
    spy.mockRestore();
    for (const mod of [{ altKey: true }, { metaKey: true }]) await key({ key: "r", ...mod });
    expect(tool()).toBe("arrow");
  });

  it("moves, deletes, crops and lets go", async () => {
    await start();
    expect((await key({ key: "ArrowLeft" })).defaultPrevented, "nothing is selected").toBe(false);
    await key({ key: "r" });
    await drag(100, 100, 150, 150);
    for (const name of ["ArrowLeft", "ArrowRight", "ArrowUp"]) expect((await key({ key: name })).defaultPrevented).toBe(true);
    await key({ key: "ArrowDown", shiftKey: true });
    await pause();
    const { json } = called("save_edits")[0]!.args as { json: string };
    expect(JSON.parse(json).items[0]).toMatchObject({ x: 100, y: 109 });
    await key({ key: "Delete" });
    await key({ key: "Backspace" });
    expect(hidden("field-item")).toEqual([true]);
    await key({ key: "Escape" });
    expect(tool()).toBe("select");
    expect((await key({ key: "Enter" })).defaultPrevented, "nothing to crop").toBe(false);
    await key({ key: "x" });
    await key({ key: "Enter" }, byId("btn-crop-cancel"));
    expect(tool(), "that is for the button").toBe("crop");
    await key({ key: "Enter" });
    expect(tool()).toBe("select");
    await click("btn-all");
    await key({ key: "a", ctrlKey: true });
    await key({ key: "Escape" });
    expect(byId("strip").classList.contains("expanded")).toBe(false);
    expect((await key({ key: "7" })).defaultPrevented).toBe(false);
  });

  it("moves the view while Space is held", async () => {
    await start();
    const { style } = byId("canvas");
    await key({ key: " ", code: "Space" }, byId("btn-copy"));
    expect(style.cursor).not.toBe("grab");
    await key({ key: " ", code: "Space" });
    expect(style.cursor).toBe("grab");
    document.dispatchEvent(new KeyboardEvent("keyup", { code: "KeyA" }));
    expect(style.cursor).toBe("grab");
    document.dispatchEvent(new KeyboardEvent("keyup", { code: "Space" }));
    expect(style.cursor).toBe("crosshair");
    await key({ key: " ", code: "Space" });
    window.dispatchEvent(new Event("blur"));
    expect(style.cursor).toBe("crosshair");
  });

  it("has a menu of the browser only where text is typed", async () => {
    await start();
    const menu = (target: EventTarget) => {
      const e = new Event("contextmenu", { bubbles: true, cancelable: true });
      target.dispatchEvent(e);
      return e.defaultPrevented;
    };
    const input = document.createElement("input");
    input.type = "text";
    document.body.append(input);
    expect([menu(byId("canvas")), menu(byId("text-box")), menu(input), menu(byId("size"))]).toEqual([true, false, false, true]);
    const over = new Event("dragover", { bubbles: true, cancelable: true });
    document.body.dispatchEvent(over);
    expect(over.defaultPrevented).toBe(true);
  });
});

describe("recordings", () => {
  const LENGTH = 10_000;
  const recording = (id = "r4", change: Partial<CaptureInfo> = {}) => capture(id, { duration: LENGTH, ...change });
  let page: Page;
  const title = (id: string) => byId(id).title;
  const disabled = (...ids: string[]) => ids.map((id) => byId<HTMLButtonElement>(id).disabled);

  beforeEach(() => {
    page = openPage();
    captures = [recording(), capture("c3")];
  });

  it("starts from the toolbar, the menu and the empty page, and the button then ends it", async () => {
    captures = [];
    await start({ settings: { recordShortcut: "Ctrl+Shift+PrintScreen" } });
    await click("btn-record");
    await click("menu-record");
    await click("btn-empty-record");
    expect(called("record_video")).toHaveLength(3);
    expect(byId("menu-record").querySelector("kbd")!.textContent).toBe("Ctrl+Shift+Print Screen");
    expect([byId("btn-record").textContent, title("btn-record")]).toEqual([
      "Record", "Record an area, a window or a screen as a video (Ctrl+Shift+Print Screen in any app)",
    ]);
    await emit("recording:active", true);
    expect([byId("btn-record").textContent, title("btn-record")]).toEqual(["Stop", "Stop the recording (Ctrl+Shift+Print Screen in any app)"]);
    await emit("recording:active", false);
    expect(byId("btn-record").textContent).toBe("Record");
  });

  it("opens in the player, and pictures in the editor", async () => {
    await start();
    expect(called("load_image"), "there is no picture to edit").toHaveLength(0);
    expect(byId<HTMLVideoElement>("video").src).toBe("http://capture.localhost/video/r4");
    expect(hidden("player", "panel", "panel-recording", "panel-info", "panel-style", "empty")).toEqual([false, false, false, false, true, true]);
    expect([byId("info-title").textContent, byId("status").textContent]).toEqual(["Recording", "0:10.0"]);
    expect(disabled("btn-copy", "btn-save", "btn-undo", "btn-fit", "btn-cut-out", "btn-restore")).toEqual([false, false, true, true, true, true]);
    expect([title("btn-copy"), title("btn-save")]).toEqual(["Copy the video without what is cut out (Ctrl+C)", "Save as MP4 (Ctrl+S)"]);
    await key({ key: "a" });
    expect(tool(), "nothing can be drawn on it").toBeUndefined();

    document.querySelector<HTMLElement>('[data-id="c3"] .shot-open')!.click();
    await settle();
    expect([current(), ...hidden("player", "panel-recording")]).toEqual(["c3", true, true]);
    expect(title("btn-save")).toBe("Save as PNG or JPEG (Ctrl+S)");
    document.querySelector<HTMLElement>('[data-id="r4"] .shot-open')!.click();
    await settle();
    expect([current(), ...hidden("player")]).toEqual(["r4", false]);
  });

  it("opens a new one at once, and tells what went wrong", async () => {
    captures = [capture("c3")];
    await start();
    await emit("capture:new", { capture: recording("r5", { title: "Demo" }), open: true });
    expect([current(), byId("info-title").textContent, called("load_edits").length]).toEqual(["r5", "Demo", 1]);
    expect(called("show_window")).toHaveLength(1);
    await emit("capture:stored", { id: "r5", copied: true, error: null });
    expect(byId("status").textContent).toBe("Copied to the clipboard");
    await emit("capture:stored", { id: "r5", copied: false, error: "The disk is full." });
    await emit("recording:failed", "No encoder.");
    page.video.send("error");
    expect(toasts()).toEqual([
      "The recording had a problem: The disk is full.", "The recording failed: No encoder.",
      "This recording can't be played. Its file may be damaged or gone.",
    ]);
  });

  it("is played and cut with the keyboard, and the cuts are saved", async () => {
    await start();
    await key({ key: " ", code: "Space" });
    expect(page.video.paused).toBe(false);
    await key({ key: " ", code: "Space", repeat: true });
    expect(page.video.paused).toBe(false);
    await key({ key: "ArrowRight", shiftKey: true });
    await key({ key: "ArrowRight", shiftKey: true });
    await key({ key: "i" });
    expect([page.video.paused, page.video.currentTime]).toEqual([true, 2]);
    await key({ key: "ArrowRight", shiftKey: true });
    await key({ key: "ArrowRight" });
    await key({ key: "ArrowLeft" });
    await key({ key: "o" });
    expect([byId("part-length").textContent, ...disabled("btn-cut-out", "btn-keep-only")]).toEqual(["0:01.0", false, false]);
    await key({ key: "Delete" });
    expect([byId("status").textContent, ...disabled("btn-undo", "btn-restore")]).toEqual(["0:09.0", false, false]);
    await pause();
    expect(called("save_edits").map((c) => c.args)).toEqual([{ id: "r4", json: '{"version":1,"cuts":[{"from":2000,"to":3000}]}' }]);
    expect(called("save_thumb"), "its preview stays").toHaveLength(0);

    await key({ key: "z", ctrlKey: true });
    expect(byId("status").textContent).toBe("0:10.0");
    await key({ key: "y", ctrlKey: true });
    expect(byId("status").textContent).toBe("0:09.0");
    await key({ key: "End" });
    await key({ key: "i" });
    await key({ key: "Home" });
    expect(page.video.currentTime).toBe(0);
    await key({ key: "Escape" });
    await key({ key: "Backspace" });
    expect(byId("status").textContent, "not all of it").toBe("0:09.0");
    expect((await key({ key: "q" })).defaultPrevented).toBe(false);
    const button = await key({ key: " ", code: "Space" }, byId("btn-play"));
    expect(button.defaultPrevented, "the button gets it").toBe(false);
  });

  it("is cut with the buttons", async () => {
    await start();
    page.video.currentTime = 2;
    await key({ key: "ArrowRight", shiftKey: true });
    await click("btn-part-end");
    await click("btn-keep-only");
    expect(byId("status").textContent).toBe("0:01.0");
    await click("btn-undo");
    await click("btn-redo");
    await click("btn-restore");
    expect(byId("status").textContent).toBe("0:10.0");
    await click("btn-part-start");
    await click("btn-cut-out");
    expect(byId("status").textContent).toBe("0:01.0");
  });

  it("opens with its cuts, also with those that aren't saved yet", async () => {
    edits = { r4: '{"version":1,"cuts":[{"from":0,"to":4000}]}' };
    const app = await start();
    expect([byId("status").textContent, page.video.currentTime]).toEqual(["0:06.0", 4]);
    fail("save_edits");
    await click("btn-restore");
    await pause();
    document.querySelector<HTMLElement>('[data-id="c3"] .shot-open')!.click();
    await settle();
    document.querySelector<HTMLElement>('[data-id="r4"] .shot-open')!.click();
    await settle();
    expect(byId("status").textContent).toBe("0:10.0");
    expect(app).toBeDefined();
  });

  it("copies and saves the parts that are kept, one at a time", async () => {
    edits = { r4: '{"version":1,"cuts":[{"from":0,"to":4000}]}' };
    await start();
    let done = () => {};
    on("copy_recording", () => new Promise<void>((resolve) => (done = resolve)));
    await key({ key: "c", ctrlKey: true });
    await key({ key: "c", ctrlKey: true });
    expect(called("copy_recording").map((c) => c.args)).toEqual([{ id: "r4", keep: [[4000, LENGTH]] }]);
    expect(disabled("btn-copy", "btn-save")).toEqual([true, true]);
    await emit("recording:progress", 40);
    expect(byId("status").textContent).toBe("Leaving out what you cut: 40%");
    done();
    await settle();
    expect([byId("status").textContent, ...disabled("btn-copy")]).toEqual(["Copied to the clipboard", false]);

    await click("btn-restore");
    on("save_recording", () => "Demo.mp4");
    await click("btn-save");
    expect(called("save_recording")[0]!.args).toEqual({ id: "r4", keep: [] });
    on("save_recording", () => null);
    await click("btn-save");
    fail("save_recording");
    await click("btn-save");
    fail("copy_recording", "no room");
    await click("btn-copy");
    expect(toasts()).toEqual(["Saved Demo.mp4", "Couldn't save: disk full", "Couldn't copy: no room"]);
    expect(called("copy_image").length + called("save_image").length).toBe(0);
  });

  it("makes a capture of a frame", async () => {
    await start();
    on("import_image", () => capture("c5"));
    page.video.videoWidth = 0;
    await click("btn-frame");
    expect(called("import_image"), "nothing is shown yet").toHaveLength(0);
    page.video.videoWidth = 400;
    await click("btn-frame");
    expect(called("import_image")[0]!.headers).toMatchObject({ "x-width": "400", "x-height": "200" });
    expect([current(), ...hidden("player")]).toEqual(["c5", true]);
    document.querySelector<HTMLElement>('[data-id="r4"] .shot-open')!.click();
    await settle();
    fail("import_image");
    await click("btn-frame");
    expect(toasts()).toEqual(["Couldn't make a picture: disk full"]);
  });

  it("is silent while something else is done", async () => {
    await start();
    const play = async () => {
      if (page.video.paused) await key({ key: " ", code: "Space" });
      expect(page.video.paused).toBe(false);
    };
    for (const id of ["btn-capture", "btn-record", "btn-all"]) {
      await play();
      await click(id);
      expect(page.video.paused, id).toBe(true);
    }
    expect((await key({ key: " ", code: "Space" })).defaultPrevented, "it is out of sight").toBe(false);
    await key({ key: "Escape" });
    await play();
    await emit("app:hidden");
    expect(page.video.paused).toBe(true);
  });

  it("is deleted like a capture, and doesn't open late", async () => {
    await start();
    const wait: ((json: null) => void)[] = [];
    on("load_edits", () => new Promise((resolve) => wait.push(resolve)));
    await emit("capture:new", { capture: capture("c6"), open: true });
    document.querySelector<HTMLElement>('[data-id="r4"] .shot-open')!.click();
    await settle();
    await emit("capture:new", { capture: capture("c7"), open: true });
    wait[0]!(null);
    await settle();
    expect([current(), ...hidden("player")]).toEqual(["c7", true]);
    on("load_edits", () => null);
    document.querySelector<HTMLElement>('[data-id="r4"] .shot-open')!.click();
    await settle();
    document.querySelector<HTMLElement>('[data-id="r4"] .shot-delete')!.click();
    await settle();
    expect(called("delete_capture")).toHaveLength(1);
    expect([current(), ...hidden("player")]).toEqual(["c7", true]);
  });

  it("changes the settings that were chosen on its bar", async () => {
    await start();
    await emit("settings:changed", { ...settings, recordMicrophone: true });
    const input = document.querySelector<HTMLInputElement>('[data-setting="recordMicrophone"]')!;
    expect(input.checked).toBe(true);
    input.click();
    await settle();
    expect(called("save_settings").at(-1)!.args).toMatchObject({ settings: { recordMicrophone: false } });
  });
});
