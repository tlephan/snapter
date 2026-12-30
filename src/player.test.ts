// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cutsToJson } from "./cuts";
import { Player } from "./player";
import { offscreen, openPage, settle, type Page } from "./test-page";
import { byId } from "./ui";

const LENGTH = 10_000;
const URL = "http://capture.localhost/video/r1";
const events = { onEdit: vi.fn(), onChange: vi.fn(), onError: vi.fn() };
let page: Page;
let player: Player;

const now = () => page.video.currentTime * 1000;
const label = (id: string) => byId(id).title;
const place = (name: string) => byId("timeline").style.getPropertyValue(name);
const shownCuts = () => [...byId("timeline-cuts").children].map((el) => [(el as HTMLElement).style.left, (el as HTMLElement).style.width]);
/** The video goes on to here, and the page draws its next frame. */
const playTo = (ms: number) => {
  page.video.currentTime = ms / 1000;
  page.frame();
};
/** Presses at a place on the timeline, which is a pixel wide for every 10 ms. */
const press = (x: number, target: Element = byId("timeline"), init: PointerEventInit = {}) =>
  target.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerId: 1, clientX: x, ...init }));
const move = (x: number) => byId("timeline").dispatchEvent(new PointerEvent("pointermove", { clientX: x }));
const release = () => byId("timeline").dispatchEvent(new PointerEvent("pointerup", {}));
const edge = (name: string) => document.querySelector(`[data-edge="${name}"]`)!;

beforeEach(() => {
  page = openPage();
  for (const f of Object.values(events)) f.mockReset();
  const timeline = byId("timeline");
  timeline.setPointerCapture = vi.fn();
  timeline.getBoundingClientRect = () => ({ left: 100, width: 1000 }) as DOMRect;
  player = new Player(events);
});
afterEach(() => vi.unstubAllGlobals());

describe("playing", () => {
  it("shows a recording from its first picture", () => {
    expect([player.isOpen, byId("player").hidden]).toEqual([false, true]);
    player.toggle();
    player.setEdge("from");
    player.keepOnly();
    expect([page.video.paused, player.picture()], "there is nothing to do yet").toEqual([true, null]);

    player.open(URL, LENGTH, null);
    expect([player.isOpen, byId("player").hidden, byId<HTMLVideoElement>("video").src]).toEqual([true, false, URL]);
    expect(byId("time").textContent).toBe("0:00.0 / 0:10.0");
    expect([label("btn-play"), label("btn-mute")]).toEqual(["Play (Space)", "Sound off"]);
    player.close();
    player.close();
    expect([player.isOpen, byId("player").hidden, byId("video").hasAttribute("src")]).toEqual([false, true, false]);
    expect(events.onError, "closing is no error").not.toHaveBeenCalled();
  });

  it("plays, stops and starts again after the end", async () => {
    player.open(URL, LENGTH, null);
    byId("btn-play").click();
    expect([page.video.paused, label("btn-play")]).toEqual([false, "Pause (Space)"]);
    playTo(2500);
    expect([byId("time").textContent, place("--at")]).toEqual(["0:02.5 / 0:10.0", "25%"]);
    expect(byId("timeline").getAttribute("aria-valuetext")).toBe("0:02.5 / 0:10.0");
    byId("video").click();
    expect(page.video.paused).toBe(true);
    playTo(3000);
    expect(byId("time").textContent, "it doesn't follow any longer").toBe("0:02.5 / 0:10.0");

    player.toggle();
    playTo(LENGTH);
    expect(page.video.paused).toBe(true);
    player.toggle();
    expect([now(), page.video.paused]).toEqual([0, false]);
    player.pause();
    page.video.works = false;
    player.toggle();
    await settle();
    expect(label("btn-play")).toBe("Play (Space)");
  });

  it("leaves out what is cut out", () => {
    const cuts = [{ from: 0, to: 1000 }, { from: 4000, to: 5000 }, { from: 9000, to: LENGTH }];
    player.open(URL, LENGTH, cutsToJson(cuts));
    expect(now()).toBe(1000);
    expect(shownCuts()).toEqual([["0%", "10%"], ["40%", "10%"], ["90%", "10%"]]);
    player.toggle();
    playTo(3990);
    expect(now()).toBe(3990);
    playTo(4010);
    expect(now()).toBe(5000);
    page.video.seeking = true;
    playTo(4020);
    expect(now(), "it is on its way").toBeCloseTo(4020);
    page.video.seeking = false;
    playTo(9001);
    expect(page.video.paused).toBe(true);
    player.toggle();
    expect(now(), "from the first part that is kept").toBe(1000);
    expect([player.keptLength, player.keep]).toEqual([7000, [[1000, 4000], [5000, 9000]]]);
  });

  it("looks for one place at a time, and ends at the last one", () => {
    player.open(URL, LENGTH, null);
    player.seek(1000);
    page.video.seeking = true;
    player.seek(2000);
    player.seek(3000);
    expect([now(), byId("time").textContent]).toEqual([1000, "0:03.0 / 0:10.0"]);
    page.video.seeking = false;
    page.video.send("seeked");
    expect(now()).toBe(3000);
    page.video.send("seeked");
    player.step(-Infinity);
    expect(now()).toBe(0);
    player.step(Infinity);
    expect(now()).toBe(LENGTH);
  });

  it("forgets the place it was looking for when it is closed", () => {
    const closeWhileSeeking = () => {
      page.video.seeking = true;
      player.seek(2000);
      player.close();
      page.video.seeking = false;
    };
    player.open(URL, LENGTH, null);
    closeWhileSeeking();
    player.open(URL, 5000, null);
    page.video.send("seeked");
    expect([now(), byId("time").textContent], "in the next recording").toEqual([0, "0:00.0 / 0:05.0"]);
    closeWhileSeeking();
    page.video.send("seeked");
    expect([now(), place("--at")], "with none open, the timeline stays as it is").toEqual([0, "40%"]);
  });

  it("can be silent, and says when it can't be played", () => {
    player.open(URL, LENGTH, null);
    byId("btn-mute").click();
    expect([byId<HTMLVideoElement>("video").muted, label("btn-mute")]).toEqual([true, "Sound on"]);
    page.video.send("error");
    expect(events.onError).toHaveBeenCalledOnce();
  });
});

describe("cutting", () => {
  beforeEach(() => player.open(URL, LENGTH, null));

  it("cuts out the part between the two ends", () => {
    expect([player.canCutOut, player.canKeepOnly, player.canUndo, player.keep]).toEqual([false, false, false, []]);
    player.undo();
    expect(events.onEdit, "there is nothing to undo").not.toHaveBeenCalled();
    player.seek(2000);
    player.setEdge("from");
    player.seek(3000);
    player.setEdge("to");
    expect([player.selection, place("--from"), place("--to")]).toEqual([{ from: 2000, to: 3000 }, "20%", "30%"]);
    expect([player.canCutOut, player.canKeepOnly]).toEqual([true, true]);
    player.cutOut();
    expect(player.cuts).toEqual([{ from: 2000, to: 3000 }]);
    expect(player.selection, "for the next one").toEqual({ from: 0, to: LENGTH });
    expect(events.onEdit).toHaveBeenCalledOnce();
    player.undo();
    expect([player.cuts, player.canUndo, player.canRedo]).toEqual([[], false, true]);
    player.redo();
    player.redo();
    expect(player.cuts).toHaveLength(1);
    player.restore();
    player.restore();
    expect([player.cuts, events.onEdit.mock.calls.length]).toEqual([[], 4]);
  });

  it("keeps only that part", () => {
    player.setEdge("from", 2000);
    player.setEdge("to", 3000);
    player.keepOnly();
    expect(player.keep).toEqual([[2000, 3000]]);
    expect(shownCuts()).toEqual([["0%", "20%"], ["30%", "70%"]]);
  });

  it("moves the other end when one goes past it", () => {
    player.setEdge("to", 3000);
    player.setEdge("from", 5000);
    expect(player.selection).toEqual({ from: 5000, to: LENGTH });
    player.setEdge("to", 4000);
    expect(player.selection).toEqual({ from: 0, to: 4000 });
    player.selectAll();
    expect(player.selection).toEqual({ from: 0, to: LENGTH });
  });

  it("follows the pointer on the timeline, and then plays on", () => {
    press(300, byId("timeline"), { button: 2 });
    expect(now()).toBe(0);
    player.toggle();
    press(300);
    expect([now(), page.video.paused]).toEqual([2000, true]);
    move(50);
    expect(now()).toBe(0);
    move(600);
    release();
    expect([now(), page.video.paused]).toEqual([5000, false]);
    move(700);
    expect(now()).toBe(5000);
  });

  it("drags the ends, which can't pass each other", () => {
    player.toggle();
    press(1100, edge("to"));
    expect(now(), "a press alone moves nothing").toBe(0);
    move(600);
    release();
    expect([player.selection.to, now(), page.video.paused]).toEqual([5000, 5000, true]);
    press(100, edge("from"));
    move(900);
    release();
    expect(player.selection.from).toBeCloseTo(5000 - 1000 / 30);
    press(600, edge("to"));
    move(0);
    release();
    expect(player.selection.to).toBeCloseTo(5000);
  });

  it("makes a picture of what is shown", () => {
    const picture = player.picture()!;
    expect([picture.width, picture.height, picture.data.length]).toEqual([400, 200, 400 * 200 * 4]);
    expect(offscreen.at(-1)!.of("drawImage")[0]!.args[0]).toBe(byId("video"));
    page.video.videoWidth = 0;
    expect(player.picture(), "it isn't loaded yet").toBeNull();
  });
});
