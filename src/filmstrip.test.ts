// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Filmstrip } from "./filmstrip";
import { settle } from "./test-page";
import type { CaptureInfo } from "./types";

const capture = (id: string, change: Partial<CaptureInfo> = {}): CaptureInfo => ({
  id, created: Date.now(), width: 40, height: 30, title: "", canvas: false, duration: null, keep: false, ...change,
});
const all = () => ["c5", "c4", "c3"].map((id) => capture(id));

let host: HTMLElement;
let strip: Filmstrip;
/** Sizes of the row. happy-dom has no layout. */
let size: Record<"clientWidth" | "clientHeight" | "scrollWidth" | "scrollHeight", number>;
const events = {
  onOpen: vi.fn(),
  onDelete: vi.fn(),
  onKeep: vi.fn(),
  loadMore: vi.fn<(id: string) => Promise<CaptureInfo[]>>(),
  isColumn: vi.fn<() => boolean>(),
};
const shots = () => [...host.children].map((el) => (el as HTMLElement).dataset.id);
const shot = (id: string) => host.querySelector<HTMLElement>(`[data-id="${id}"]`)!;
const image = (id: string) => shot(id).querySelector("img")!;
const send = (target: Element, type: string, init: object = {}) => {
  const e = Object.assign(new Event(type, { bubbles: true, cancelable: true }), init);
  target.dispatchEvent(e);
  return e.defaultPrevented;
};

beforeEach(() => {
  for (const f of Object.values(events)) f.mockReset();
  events.loadMore.mockResolvedValue([]);
  events.isColumn.mockReturnValue(false);
  document.body.innerHTML = "<div></div>";
  host = document.body.firstElementChild as HTMLElement;
  size = { clientWidth: 500, clientHeight: 100, scrollWidth: 5000, scrollHeight: 100 };
  for (const name of Object.keys(size) as (keyof typeof size)[]) Object.defineProperty(host, name, { get: () => size[name] });
  strip = new Filmstrip(host, events);
});
afterEach(() => vi.restoreAllMocks());

it("names each capture by its title, or by what it is", () => {
  strip.fill([capture("c3", { title: "Notes" }), capture("c2", { canvas: true }), capture("c1")], 60);
  const titles = [...host.querySelectorAll<HTMLElement>(".shot-open")].map((el) => el.title.split("\n")[0]);
  expect(titles).toEqual(["Notes", "Canvas", "40 × 30"]);
  expect(strip.isEmpty).toBe(false);
  strip.fill([], 60);
  expect(strip.isEmpty).toBe(true);
});

it("says how long a recording is", () => {
  strip.fill([capture("c2", { duration: 72_400 }), capture("c1")], 60);
  const open = shot("c2").querySelector<HTMLElement>(".shot-open")!;
  expect(open.title.split("\n")[0]).toBe("Recording");
  expect(open.getAttribute("aria-label")).toContain("Recording, 1:12, ");
  expect([...host.querySelectorAll(".shot-length")].map((el) => el.textContent)).toEqual(["1:12"]);
});

it("opens and deletes with a click, but not between captures", () => {
  strip.fill(all(), 60);
  host.click();
  expect(events.onOpen).not.toHaveBeenCalled();
  image("c4").click();
  shot("c3").querySelector<HTMLElement>(".shot-delete")!.click();
  expect(events.onOpen.mock.calls).toEqual([["c4"]]);
  expect(events.onDelete.mock.calls).toEqual([["c3"]]);
});

it("marks what is kept, and changes that with a click", () => {
  strip.fill([capture("c3", { keep: true, title: "Notes" }), capture("c2")], 60);
  const button = (id: string) => shot(id).querySelector<HTMLElement>(".shot-keep")!;
  const kept = () => ["c3", "c2"].map((id) => [button(id).getAttribute("aria-pressed"), button(id).title]);
  const [on, off] = [["true", "Kept when old captures are deleted"], ["false", "Keep when old captures are deleted"]];
  expect(kept()).toEqual([on, off]);
  expect(button("c3").getAttribute("aria-label")).toBe("Keep Notes when old captures are deleted");
  button("c3").click();
  button("c2").click();
  expect(events.onKeep.mock.calls).toEqual([["c3", false], ["c2", true]]);
  expect(kept(), "only once it is saved").toEqual([on, off]);
  strip.setKept("c3", false);
  strip.setKept("c2", true);
  strip.setKept("gone", true);
  expect(kept()).toEqual([off, on]);
  expect([strip.info("c3")!.keep, strip.info("c2")!.keep]).toEqual([false, true]);
  expect(events.onOpen).not.toHaveBeenCalled();
});

it("puts a capture where it belongs, once", () => {
  strip.fill(all(), 60);
  strip.select("c6");
  const scroll = vi.spyOn(host, "scrollTo");
  strip.add(capture("c1"), true);
  expect(scroll).not.toHaveBeenCalled();
  strip.add(capture("c6"), false);
  expect(scroll).toHaveBeenCalledOnce();
  strip.add(capture("c4"), true);
  expect(shots()).toEqual(["c6", "c5", "c4", "c3", "c1"]);
  expect(shot("c6").classList.contains("current"), "it was selected before it came").toBe(true);
  expect([image("c6").hidden, image("c1").hidden]).toEqual([true, false]);
});

it("loads a preview again when there is a new one", () => {
  strip.fill(all(), 60);
  const before = image("c4").src;
  strip.refresh("c4");
  strip.refresh("gone");
  expect(image("c4").src).not.toBe(before);
});

it("knows what to open when one is gone", () => {
  strip.fill(all(), 60);
  expect(["c5", "c4", "c3"].map((id) => strip.neighbor(id))).toEqual(["c4", "c3", "c4"]);
  strip.remove("c5");
  strip.remove("c4");
  strip.remove("gone");
  expect([strip.neighbor("c3"), shots()]).toEqual([null, ["c3"]]);
});

it("marks the open capture", () => {
  strip.fill(all(), 60);
  const current = () => host.querySelector<HTMLElement>(".current")?.dataset.id;
  strip.select("c4");
  strip.select("c3");
  expect(current()).toBe("c3");
  expect(shot("c4").querySelector(".shot-open")!.getAttribute("aria-current")).toBe("false");
  strip.onShown();
  expect(current()).toBe("c3");
  strip.select(null);
  expect(current()).toBeUndefined();
  strip.onShown();
  strip.select("gone");
  expect(current()).toBeUndefined();
});

it("goes along the row with the arrow keys, and deletes with Delete", () => {
  strip.fill(all(), 60);
  const focused = () => document.activeElement?.closest<HTMLElement>(".shot")?.dataset.id;
  const press = (key: string) => send(document.activeElement!, "keydown", { key });
  expect(send(host, "keydown", { key: "ArrowRight" }), "beside the captures").toBe(false);
  shot("c5").querySelector<HTMLElement>(".shot-open")!.focus();
  expect(press("ArrowRight")).toBe(true);
  expect(focused()).toBe("c4");
  press("ArrowLeft");
  expect(press("ArrowLeft"), "at the start").toBe(false);
  expect(press("a")).toBe(false);
  expect(focused()).toBe("c5");
  expect(press("Delete")).toBe(true);
  expect(focused()).toBe("c4");
  press("ArrowRight");
  press("Delete");
  expect(focused(), "the last one goes back").toBe("c4");
  expect(events.onDelete.mock.calls).toEqual([["c5"], ["c3"]]);
  strip.fill([capture("c1")], 60);
  shot("c1").querySelector<HTMLElement>(".shot-open")!.focus();
  press("Delete");
  expect(events.onDelete).toHaveBeenLastCalledWith("c1");
});

it("deletes only one while Delete is held down", () => {
  strip.fill(all(), 60);
  shot("c5").querySelector<HTMLElement>(".shot-open")!.focus();
  send(document.activeElement!, "keydown", { key: "Delete" });
  expect(send(document.activeElement!, "keydown", { key: "Delete", repeat: true })).toBe(true);
  expect(events.onDelete.mock.calls).toEqual([["c5"]]);
});

it("goes along a column with the up and down keys, too", () => {
  strip.fill(all(), 60);
  const press = (key: string) => {
    send(document.activeElement!, "keydown", { key });
    return document.activeElement?.closest<HTMLElement>(".shot")?.dataset.id;
  };
  shot("c5").querySelector<HTMLElement>(".shot-open")!.focus();
  expect(press("ArrowDown"), "a row").toBe("c5");
  events.isColumn.mockReturnValue(true);
  expect(["ArrowDown", "ArrowRight", "ArrowUp", "ArrowLeft"].map(press)).toEqual(["c4", "c3", "c4", "c5"]);
});

it("scrolls sideways with the wheel, unless it has several rows", () => {
  const wheel = (init: object) => send(host, "wheel", { deltaY: 30, ctrlKey: false, ...init });
  expect(wheel({})).toBe(true);
  expect(host.scrollLeft).toBe(30);
  expect(wheel({ deltaY: 0 })).toBe(false);
  expect(wheel({ ctrlKey: true })).toBe(false);
  size.scrollHeight = 900;
  expect(wheel({})).toBe(false);
  expect(host.scrollLeft).toBe(30);
});

it("loads more near its end, one page at a time", async () => {
  strip.fill(all(), 3);
  await strip.loadIfNearEnd();
  expect(events.loadMore, "far from it").not.toHaveBeenCalled();
  size.scrollWidth = 1000;
  size.clientWidth = 0;
  await strip.loadIfNearEnd();
  expect(events.loadMore, "hidden").not.toHaveBeenCalled();
  size.clientWidth = 500;
  events.loadMore.mockResolvedValueOnce([capture("c3"), capture("c2")]);
  send(host, "scroll");
  void strip.loadIfNearEnd();
  await settle();
  expect(events.loadMore.mock.calls).toEqual([["c3"]]);
  expect(shots()).toEqual(["c5", "c4", "c3", "c2"]);
  await strip.loadIfNearEnd();
  await strip.loadIfNearEnd();
  expect(events.loadMore, "there was nothing more").toHaveBeenCalledTimes(2);
});

it("stops loading when that fails, and has nothing to load when empty", async () => {
  size.scrollWidth = 500;
  strip.fill([], 0);
  await strip.loadIfNearEnd();
  expect(events.loadMore).not.toHaveBeenCalled();
  strip.fill(all(), 3);
  events.loadMore.mockRejectedValue("disk error");
  await strip.loadIfNearEnd();
  await strip.loadIfNearEnd();
  expect(events.loadMore).toHaveBeenCalledOnce();
});
