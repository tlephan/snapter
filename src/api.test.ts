import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { api, errorText, previewUrl, videoUrl } from "./api";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => undefined) }));
const rust = vi.mocked(invoke);

beforeEach(() => void rust.mockClear());
afterEach(() => vi.unstubAllGlobals());

it("reads every kind of error", () => {
  const loop: { self?: unknown } = {};
  loop.self = loop;
  expect(["disk full", new Error("no"), { code: 5 }, loop].map(errorText)).toEqual(["disk full", "no", '{"code":5}', "[object Object]"]);
});

it("reads the size of an image before its pixels", async () => {
  const buffer = new ArrayBuffer(8 + 2 * 1 * 4);
  new Uint32Array(buffer, 0, 2).set([2, 1]);
  new Uint8Array(buffer, 8).set([1, 2, 3, 4, 5, 6, 7, 8]);
  rust.mockResolvedValue(buffer);
  expect(await api.loadImage("c1")).toEqual({ width: 2, height: 1, data: new Uint8ClampedArray([1, 2, 3, 4, 5, 6, 7, 8]) });
  await api.loadImage("c1", true);
  expect(rust.mock.calls.map((c) => c[1])).toEqual([{ id: "c1", peek: false }, { id: "c1", peek: true }]);
  rust.mockResolvedValue(undefined);
});

it("sends the pixels of an image, and no others that share their memory", async () => {
  const data = new Uint8ClampedArray(new ArrayBuffer(12), 4, 4);
  data.fill(9);
  await api.copyImage({ width: 1, height: 1, data });
  await api.saveThumb("c1", { width: 1, height: 1, data });
  const [first, second] = rust.mock.calls;
  expect(first).toEqual(["copy_image", new Uint8Array([9, 9, 9, 9]), { headers: { "x-width": "1", "x-height": "1", "x-id": "" } }]);
  expect(second![2]).toMatchObject({ headers: { "x-id": "c1" } });
});

it("captures at once unless told otherwise, and never fails to log", async () => {
  await api.capture("area");
  await api.capture("screen", 3);
  expect(rust.mock.calls.map((c) => c[1])).toEqual([{ mode: "area", delaySeconds: 0 }, { mode: "screen", delaySeconds: 3 }]);
  rust.mockRejectedValueOnce("closed");
  await expect(api.log("warn", "x")).resolves.toBeUndefined();
});

it("asks for a preview by id and version", () => {
  expect(previewUrl("c1", 4)).toBe("http://capture.localhost/c1?v=4");
  expect(videoUrl("c1")).toBe("http://capture.localhost/video/c1");
  vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)" });
  expect(previewUrl("c1", 4), "on a Mac").toBe("capture://localhost/c1?v=4");
});
