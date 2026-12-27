// Which part of the image is on the canvas, and how large. Pure, so it can be tested.
//
// "View" coordinates are the canvas's own pixels. At 100%, one image pixel is one of them, so a
// screenshot looks exactly like the screen did, whatever the display's scaling.

import type { Point, Rect, Size } from "./model";

export const ZOOM_MIN = 0.05;
export const ZOOM_MAX = 16;
/** Free space around an image that is fitted into the view. */
const MARGIN = 16;
/** At least this much of the image stays in view when moving it around. */
const KEEP = 60;

/**
 * How far apart grid lines are, in image pixels: the smallest of 1, 2, 5, 10, 20, 50 and so on that is
 * at least `apart` view pixels.
 */
export function gridStep(scale: number, apart: number): number {
  const least = Math.max(1, apart / scale);
  const power = 10 ** Math.floor(Math.log10(least));
  return power * [1, 2, 5, 10].find((n) => n * power >= least)!;
}

export class View {
  /** View pixels per image pixel. */
  scale = 1;
  /** Where the top left corner of `area` is. */
  private ox = 0;
  private oy = 0;
  /** Whether the image is kept fitted into the view when that changes size. */
  private fitted = true;
  private area: Rect = { x: 0, y: 0, w: 1, h: 1 };
  private size: Size = { w: 1, h: 1 };

  /** Shows another part of the image (or another image). */
  show(area: Rect, refit: boolean): void {
    const same = area.x === this.area.x && area.y === this.area.y && area.w === this.area.w && area.h === this.area.h;
    this.area = area;
    if (refit) this.fitted = true;
    if (!same || refit) this.settle();
  }

  resize(size: Size): void {
    // What is in the middle stays there.
    this.ox += (size.w - this.size.w) / 2;
    this.oy += (size.h - this.size.h) / 2;
    this.size = size;
    this.settle();
  }

  private get fitScale(): number {
    const w = Math.max(1, this.size.w - 2 * MARGIN);
    const h = Math.max(1, this.size.h - 2 * MARGIN);
    // Never enlarged: that would only make it blurry.
    return Math.max(ZOOM_MIN, Math.min(1, w / this.area.w, h / this.area.h));
  }

  fit(): void {
    this.fitted = true;
    this.settle();
  }

  /** Changes the scale; the point `at` (or the middle) stays where it is. */
  zoomTo(scale: number, at: Point = { x: this.size.w / 2, y: this.size.h / 2 }): void {
    const before = this.toImage(at);
    this.fitted = false;
    this.scale = Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, scale));
    this.ox = at.x - (before.x - this.area.x) * this.scale;
    this.oy = at.y - (before.y - this.area.y) * this.scale;
    this.settle();
  }

  pan(dx: number, dy: number): void {
    this.ox += dx;
    this.oy += dy;
    this.settle();
  }

  /** Whether some of the image is outside the view. */
  get overflows(): boolean {
    return this.area.w * this.scale > this.size.w || this.area.h * this.scale > this.size.h;
  }

  private settle(): void {
    if (this.fitted) this.scale = this.fitScale;
    const place = (offset: number, image: number, view: number) => {
      const length = image * this.scale;
      if (this.fitted || length <= view) return Math.round((view - length) / 2);
      const keep = Math.min(KEEP, length);
      // On whole pixels, or a screenshot at 100% would be blurry.
      return Math.round(Math.min(view - keep, Math.max(keep - length, offset)));
    };
    this.ox = place(this.ox, this.area.w, this.size.w);
    this.oy = place(this.oy, this.area.h, this.size.h);
  }

  toImage(p: Point): Point {
    return { x: (p.x - this.ox) / this.scale + this.area.x, y: (p.y - this.oy) / this.scale + this.area.y };
  }

  toView(p: Point): Point {
    return { x: (p.x - this.area.x) * this.scale + this.ox, y: (p.y - this.area.y) * this.scale + this.oy };
  }

  /** The visible part of the image, in view coordinates. */
  get frame(): Rect {
    return { x: this.ox, y: this.oy, w: this.area.w * this.scale, h: this.area.h * this.scale };
  }

  /**
   * Where grid lines are that can be seen, in view coordinates. They are counted from the top left
   * corner, and at least `apart` from each other.
   */
  gridLines(apart: number): { xs: number[]; ys: number[] } {
    const step = gridStep(this.scale, apart) * this.scale;
    const along = (start: number, length: number, view: number) => {
      const lines: number[] = [];
      // None right before the edge: it would look like a second edge, and could stick out.
      const end = Math.min(length - apart / 8, view - start);
      for (let i = Math.max(1, Math.ceil(-start / step)); i * step < end; i++) lines.push(Math.round(start + i * step));
      return lines;
    };
    const { x, y, w, h } = this.frame;
    return { xs: along(x, w, this.size.w), ys: along(y, h, this.size.h) };
  }
}
