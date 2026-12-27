import { expect, it } from "vitest";
import { View, ZOOM_MAX, ZOOM_MIN } from "./view";

function view(w: number, h: number): View {
  const v = new View();
  v.resize({ w: 1032, h: 732 });
  v.show({ x: 0, y: 0, w, h }, true);
  return v;
}

it("fits large images and never enlarges small ones", () => {
  expect(view(2000, 1000).scale).toBe(0.5);
  expect(view(2000, 1000).frame).toEqual({ x: 16, y: 116, w: 1000, h: 500 });
  expect(view(100, 50).scale).toBe(1);
  expect(view(100, 51).frame).toEqual({ x: 466, y: 341, w: 100, h: 51 });
});

it("keeps the point under the pointer when zooming", () => {
  const v = view(4000, 3000);
  const at = { x: 300, y: 200 };
  const before = v.toImage(at);
  for (const scale of [1, 2.5, 1.3]) {
    v.zoomTo(scale, at);
    const after = v.toImage(at);
    expect(Math.abs(after.x - before.x)).toBeLessThan(2);
    expect(Math.abs(after.y - before.y)).toBeLessThan(2);
  }
  v.zoomTo(1000);
  expect(v.scale).toBe(ZOOM_MAX);
  v.zoomTo(0);
  expect(v.scale).toBe(ZOOM_MIN);
});

it("converts back and forth, with a crop", () => {
  const v = view(4000, 3000);
  v.show({ x: 500, y: 300, w: 800, h: 600 }, true);
  expect(v.scale).toBe(1);
  expect(v.toView({ x: 500, y: 300 })).toEqual({ x: v.frame.x, y: v.frame.y });
  const p = { x: 777, y: 432 };
  expect(v.toImage(v.toView(p))).toEqual(p);
});

it("never loses the image", () => {
  const v = view(4000, 3000);
  v.pan(99999, 99999);
  expect(v.scale).toBeLessThan(1); // fitted: there is nothing to move
  v.zoomTo(1);
  v.pan(99999, -99999);
  expect(v.frame).toEqual({ x: 972, y: -2940, w: 4000, h: 3000 });
  v.zoomTo(0.1);
  expect(v.frame).toEqual({ x: 316, y: 216, w: 400, h: 300 });
});

it("stays fitted when the window changes, until zoomed", () => {
  const v = view(2000, 1000);
  v.resize({ w: 532, h: 732 });
  expect(v.scale).toBe(0.25);
  v.zoomTo(1);
  v.resize({ w: 1032, h: 732 });
  expect(v.scale).toBe(1);
  expect(v.overflows).toBe(true);
  v.fit();
  expect(v.scale).toBe(0.5);
  expect(v.overflows).toBe(false);
});

it("stays where it is when the same part is shown again", () => {
  const v = view(4000, 3000);
  v.zoomTo(1);
  v.pan(-500, -400);
  const before = v.frame;
  v.show({ x: 0, y: 0, w: 4000, h: 3000 }, false);
  expect(v.frame).toEqual(before);
  // Another part keeps the zoom, unless it is to be fitted.
  for (const area of [{ x: 5, y: 0, w: 4000, h: 3000 }, { x: 5, y: 5, w: 4000, h: 3000 }, { x: 5, y: 5, w: 90, h: 3000 }, { x: 5, y: 5, w: 90, h: 80 }]) {
    v.show(area, false);
    expect(v.scale).toBe(1);
    expect(v.frame).toMatchObject({ w: area.w, h: area.h });
  }
  v.show({ x: 0, y: 0, w: 4000, h: 3000 }, true);
  expect(v.scale).toBeLessThan(1);
});
