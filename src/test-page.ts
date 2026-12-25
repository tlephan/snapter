// For the tests only: what the window's code needs of a browser. The page is the real index.html;
// a canvas doesn't draw, but keeps a list of what it was told to.

import { vi } from "vitest";
import html from "../index.html?raw";

export interface Call {
  name: string;
  args: unknown[];
  /** The canvas's settings at that moment: `fillStyle`, `globalAlpha` and so on. */
  with: Record<string, unknown>;
}

export interface FakeContext {
  ctx: CanvasRenderingContext2D;
  calls: Call[];
  /** The calls of one method. */
  of: (name: string) => Call[];
}

/** A text is ten pixels wide per letter, whatever its size. */
export function fakeContext(canvas: unknown = null): FakeContext {
  const calls: Call[] = [];
  const saved: Record<string, unknown>[] = [];
  let state: Record<string, unknown> = { globalCompositeOperation: "source-over", globalAlpha: 1 };
  const special: Record<string, (...args: never[]) => unknown> = {
    save: () => void saved.push({ ...state }),
    restore: () => void (state = saved.pop() ?? state),
    measureText: (text: string) => ({ width: text.length * 10 }),
    getImageData: (_x: number, _y: number, w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
  };
  const ctx = new Proxy(
    {},
    {
      get: (_, name: string) => {
        if (name === "canvas") return canvas;
        if (name in state) return state[name];
        return (...args: never[]) => {
          calls.push({ name, args, with: { ...state } });
          return special[name]?.(...args);
        };
      },
      set: (_, name: string, value) => {
        state[name] = value;
        return true;
      },
    },
  ) as CanvasRenderingContext2D;
  return { ctx, calls, of: (name) => calls.filter((c) => c.name === name) };
}

/** Every `OffscreenCanvas` made since `stubCanvas`, oldest first. */
export const offscreen: (FakeContext & { width: number; height: number })[] = [];

/** `OffscreenCanvas`, `ImageData` and `createImageBitmap`, which also work without a page. */
export function stubCanvas(): void {
  offscreen.length = 0;
  vi.stubGlobal(
    "OffscreenCanvas",
    class {
      private readonly fake: FakeContext;
      constructor(readonly width: number, readonly height: number) {
        this.fake = fakeContext(this);
        offscreen.push({ ...this.fake, width, height });
      }
      getContext = () => this.fake.ctx;
    },
  );
  vi.stubGlobal(
    "ImageData",
    class {
      constructor(readonly data: Uint8ClampedArray, readonly width: number, readonly height: number) {}
    },
  );
  vi.stubGlobal(
    "createImageBitmap",
    vi.fn(async (from: { width?: number; height?: number }) => bitmap(from.width ?? 40, from.height ?? 30)),
  );
}

export function bitmap(width: number, height: number): ImageBitmap {
  return { width, height, close: vi.fn() };
}

export const pixels = (width: number, height: number) => ({ width, height, data: new Uint8ClampedArray(width * height * 4) });

/** Size of the canvas on the page. An image that fits is shown in its middle, at 100%. */
export const VIEW = { w: 1000, h: 800 };

/** The video of an open recording. happy-dom plays none. */
export interface FakeVideo {
  paused: boolean;
  /** In seconds, as in the browser. */
  currentTime: number;
  seeking: boolean;
  videoWidth: number;
  videoHeight: number;
  /** Whether it can be played. */
  works: boolean;
  /** Tells the page that something happened to it. */
  send: (type: string) => void;
}

function fakeVideo(): FakeVideo {
  const el = document.getElementById("video") as HTMLVideoElement;
  const send = (type: string) => void el.dispatchEvent(new Event(type));
  const video: FakeVideo = { paused: true, currentTime: 0, seeking: false, videoWidth: 400, videoHeight: 200, works: true, send };
  const same = (name: keyof FakeVideo) => ({ configurable: true, get: () => video[name], set: (v: never) => void ((video[name] as unknown) = v) });
  const names = ["paused", "currentTime", "seeking", "videoWidth", "videoHeight"] as const;
  Object.defineProperties(el, {
    ...Object.fromEntries(names.map((name) => [name, same(name)])),
    play: {
      value: async () => {
        if (!video.works) throw new Error("no video");
        video.paused = false;
        send("play");
      },
    },
    pause: {
      value: () => {
        if (video.paused) return;
        video.paused = true;
        send("pause");
      },
    },
    load: { value: () => send("error") },
  });
  return video;
}

export interface Page {
  /** What was drawn on the canvas of the editor. */
  canvas: FakeContext;
  size: { w: number; h: number };
  video: FakeVideo;
  /** Draws the next frame, if one was asked for. */
  frame: () => void;
  /** Tells the page that the canvas has another size. */
  resized: () => void;
}

/** Takes the listeners of the page before off the document and the window, which outlive it. */
let forgetListeners = () => {};

function trackListeners(): void {
  forgetListeners();
  const added: (() => void)[] = [];
  const spies = [document, window].map((target: EventTarget) => {
    const add = target.addEventListener.bind(target);
    return vi.spyOn(target, "addEventListener").mockImplementation((...args) => {
      added.push(() => target.removeEventListener(...args));
      add(...args);
    });
  });
  forgetListeners = () => {
    for (const remove of added) remove();
    for (const spy of spies) spy.mockRestore();
  };
}

/** Puts index.html on the page, with everything that happy-dom leaves out. */
export function openPage(): Page {
  stubCanvas();
  trackListeners();
  document.documentElement.removeAttribute("style");
  delete document.documentElement.dataset.theme;
  delete document.documentElement.dataset.os;
  document.body.innerHTML = html.slice(html.indexOf("<body>") + 6, html.indexOf("<script"));

  const canvas = fakeContext();
  const size = { ...VIEW };
  const el = document.getElementById("canvas") as HTMLCanvasElement;
  Object.defineProperties(el, {
    clientWidth: { get: () => size.w },
    clientHeight: { get: () => size.h },
    getContext: { value: () => canvas.ctx },
    setPointerCapture: { value: () => undefined },
  });
  let resized = () => {};
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(f: () => void) {
        resized = f;
      }
      observe = () => undefined;
    },
  );
  let next: (() => void) | null = null;
  vi.stubGlobal("requestAnimationFrame", (f: () => void) => ((next = f), 1));
  vi.stubGlobal("cancelAnimationFrame", () => (next = null));
  for (const popover of document.querySelectorAll<HTMLElement>("[popover]")) popover.hidePopover = vi.fn();
  return { canvas, size, video: fakeVideo(), frame: () => next?.(), resized: () => resized() };
}

/** Has the page run on a Mac until `vi.unstubAllGlobals`. */
export function useMac(): void {
  const agent = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";
  vi.stubGlobal("navigator", Object.create(navigator, { userAgent: { value: agent } }));
}

/** Lets everything that waits for a promise go on. */
export async function settle(): Promise<void> {
  for (let i = 0; i < 40; i++) await Promise.resolve();
}
