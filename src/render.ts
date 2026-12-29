// Draws a capture with its edits. The editor, the copied or saved image and the preview all use
// this, so what you see is what you get.

import {
  blurArea,
  dashesAlong,
  dashesOf,
  layerOf,
  outlineDashes,
  textBox,
  visibleArea,
  type BlurItem,
  type BoxItem,
  type CalloutItem,
  type Doc,
  type Item,
  type LineItem,
  type Measure,
  type PictureItem,
  type Rect,
  type StepItem,
  type StrokeItem,
  type TextItem,
} from "./model";
import type { Pixels } from "./types";

type Ctx = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;

/** What is drawn on: the captured image, and the pictures put on it by the name of their file. */
export interface Images {
  image: ImageBitmap;
  pictures: Map<string, ImageBitmap>;
}

export const FONT_FAMILY = '"Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif';
export const LINE_HEIGHT = 1.25;
const fontOf = (size: number) => `600 ${size}px ${FONT_FAMILY}`;

const canvas2d = (w: number, h: number, options?: CanvasRenderingContext2DSettings): OffscreenCanvasRenderingContext2D =>
  new OffscreenCanvas(w, h).getContext("2d", options)!;

/* ------------------------------------------------------------------ text */

let ruler: Ctx | null = null;

export const measure: Measure = (text, size) => {
  ruler ??= canvas2d(1, 1);
  ruler.font = fontOf(size);
  const lines = text.split("\n");
  // Not spread into `Math.max`: a text can have more lines than a call can have arguments.
  let w = size * 0.3;
  for (const line of lines) w = Math.max(w, ruler.measureText(line).width);
  return { w, h: lines.length * size * LINE_HEIGHT };
};

function drawLines(ctx: Ctx, text: string, size: number, x: number, y: number): void {
  ctx.font = fontOf(size);
  ctx.textBaseline = "alphabetic";
  text.split("\n").forEach((line, i) => {
    // The baseline a browser gives a line of this height, so nothing jumps after editing.
    ctx.fillText(line, x, y + size * (i * LINE_HEIGHT + 0.98));
  });
}

/** Black or white, whichever reads better on `color`. */
export function textOn(color: string): string {
  const channel = (at: number) => {
    const c = parseInt(color.slice(at, at + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  const luminance = 0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5);
  return luminance > 0.4 ? "#1a1a1a" : "#ffffff";
}

/* ------------------------------------------------------------------ items */

function setShadow(ctx: Ctx, item: Item, scale: number): void {
  if (!item.shadow) return;
  // Shadows ignore the canvas's own scaling.
  const reach = Math.min(6, 2 + item.size * 0.12) * scale;
  ctx.shadowColor = "rgba(0, 0, 0, 0.42)";
  ctx.shadowBlur = reach * 1.6;
  ctx.shadowOffsetX = reach * 0.3;
  ctx.shadowOffsetY = reach * 0.6;
}

/** A shaft that gets wider toward the head, filled in one go with it, so its shadow has no seams. */
function drawArrow(ctx: Ctx, item: LineItem): void {
  const { x1, y1, x2, y2, size, color } = item;
  const length = Math.hypot(x2 - x1, y2 - y1);
  if (length < 0.5) return;
  const head = Math.min(length, size * 3.4 + 4);
  const wing = head * 0.52;
  const shaft = Math.min(size / 2, wing * 0.5);
  const neck = length - head * 0.86;
  const wide = (x: number) => shaft * (0.45 + (0.55 * x) / neck);
  ctx.save();
  ctx.translate(x1, y1);
  ctx.rotate(Math.atan2(y2 - y1, x2 - x1));
  ctx.beginPath();
  // The last dash, or all of a solid shaft, is one shape with the head.
  let from = 0;
  const dashes = dashesAlong(item.lineStyle, shaft * 2, neck);
  for (let i = 0; i + 2 < dashes.length; i += 2) {
    const to = from + dashes[i]!;
    ctx.moveTo(from, -wide(from));
    ctx.lineTo(to, -wide(to));
    ctx.lineTo(to, wide(to));
    ctx.lineTo(from, wide(from));
    ctx.closePath();
    from = to + dashes[i + 1]!;
  }
  ctx.moveTo(from, -wide(from));
  ctx.lineTo(neck, -shaft);
  ctx.lineTo(length - head, -wing);
  ctx.lineTo(length, 0);
  ctx.lineTo(length - head, wing);
  ctx.lineTo(neck, shaft);
  ctx.lineTo(from, wide(from));
  ctx.closePath();
  ctx.fillStyle = color;
  ctx.fill();
  ctx.restore();
}

/** Round ends would reach into the gaps between dashes. */
const capOf = (item: LineItem | StrokeItem): CanvasLineCap => (item.lineStyle === "solid" ? "round" : "butt");

function drawLine(ctx: Ctx, item: LineItem): void {
  ctx.beginPath();
  ctx.moveTo(item.x1, item.y1);
  ctx.lineTo(item.x2, item.y2);
  ctx.lineWidth = item.size;
  ctx.lineCap = capOf(item);
  ctx.setLineDash(dashesAlong(item.lineStyle, item.size, Math.hypot(item.x2 - item.x1, item.y2 - item.y1)));
  ctx.strokeStyle = item.color;
  ctx.stroke();
}

function drawBox(ctx: Ctx, item: BoxItem): void {
  const { x, y, w, h, size, color, fill } = item;
  const radius = Math.min(size * 0.8, w / 2, h / 2);
  ctx.beginPath();
  if (item.type === "rect") ctx.roundRect(x, y, w, h, radius);
  else ctx.ellipse(x + w / 2, y + h / 2, w / 2, h / 2, 0, 0, Math.PI * 2);
  if (fill !== "none") {
    ctx.save();
    if (fill === "tint") {
      // The outline casts the shadow; a second one would show through.
      ctx.shadowColor = "transparent";
      ctx.globalAlpha = 0.22;
    }
    ctx.fillStyle = color;
    ctx.fill();
    ctx.restore();
    if (fill === "solid") return;
  }
  const { dashes, offset } = outlineDashes(item, radius);
  ctx.setLineDash(dashes);
  ctx.lineDashOffset = offset;
  ctx.lineWidth = size;
  ctx.strokeStyle = color;
  ctx.stroke();
}

function drawStroke(ctx: Ctx, item: StrokeItem): void {
  const p = item.points;
  ctx.beginPath();
  ctx.moveTo(p[0]!, p[1]!);
  // Curves through the middle of each pair of points: smooth without going astray.
  for (let i = 2; i + 3 < p.length; i += 2) {
    ctx.quadraticCurveTo(p[i]!, p[i + 1]!, (p[i]! + p[i + 2]!) / 2, (p[i + 1]! + p[i + 3]!) / 2);
  }
  ctx.lineTo(p.at(-2)!, p.at(-1)!);
  ctx.lineWidth = item.size;
  ctx.lineJoin = "round";
  ctx.setLineDash(dashesOf(item.lineStyle, item.size));
  ctx.strokeStyle = item.color;
  if (item.type === "pen") {
    ctx.lineCap = capOf(item);
    ctx.stroke();
    return;
  }
  // Like a real highlighter it darkens, which keeps text readable, but on a dark picture that
  // can't be seen. A thin coat on top shows there.
  ctx.lineCap = "butt";
  ctx.globalCompositeOperation = "multiply";
  ctx.stroke();
  ctx.globalCompositeOperation = "source-over";
  ctx.globalAlpha = 0.2;
  ctx.stroke();
}

function drawText(ctx: Ctx, item: TextItem, scale: number, withText: boolean): void {
  const solid = item.fill === "solid";
  if (solid) {
    const box = textBox(item, measure);
    ctx.fillStyle = item.color;
    ctx.beginPath();
    ctx.roundRect(box.x, box.y, box.w, box.h, item.size * 0.25);
    ctx.fill();
    ctx.shadowColor = "transparent";
  } else if (item.shadow) {
    // Closer than other shadows, so letters stay crisp.
    ctx.shadowBlur = Math.min(4, 1 + item.size * 0.06) * scale;
    ctx.shadowOffsetX = 0;
    ctx.shadowOffsetY = Math.min(2, item.size * 0.03) * scale;
  }
  if (!withText) return;
  ctx.fillStyle = solid ? textOn(item.color) : item.color;
  drawLines(ctx, item.text, item.size, item.x, item.y);
}

function drawCallout(ctx: Ctx, item: CalloutItem, withText: boolean): void {
  const { x, y, w, h } = textBox(item, measure);
  ctx.beginPath();
  ctx.roundRect(x, y, w, h, Math.min(item.size * 0.45, h / 2));
  const outside = item.tx < x || item.tx > x + w || item.ty < y || item.ty > y + h;
  if (outside) {
    const [dx, dy] = [item.tx - item.x, item.ty - item.y];
    const length = Math.hypot(dx, dy);
    const base = Math.min(h, w) * 0.28;
    // Drawn the same way round as the bubble: the other way, the overlap would be a hole.
    ctx.moveTo(item.x + (dy / length) * base, item.y - (dx / length) * base);
    ctx.lineTo(item.tx, item.ty);
    ctx.lineTo(item.x - (dy / length) * base, item.y + (dx / length) * base);
    ctx.closePath();
  }
  ctx.fillStyle = item.color;
  ctx.fill();
  if (!withText) return;
  ctx.shadowColor = "transparent";
  ctx.fillStyle = textOn(item.color);
  const text = measure(item.text, item.size);
  drawLines(ctx, item.text, item.size, item.x - text.w / 2, item.y - text.h / 2);
}

function drawStep(ctx: Ctx, item: StepItem): void {
  const radius = item.size / 2;
  const edge = item.size * 0.06;
  ctx.beginPath();
  ctx.arc(item.x, item.y, radius, 0, Math.PI * 2);
  ctx.fillStyle = "#ffffff";
  ctx.fill();
  ctx.shadowColor = "transparent";
  ctx.beginPath();
  ctx.arc(item.x, item.y, radius - edge, 0, Math.PI * 2);
  ctx.fillStyle = item.color;
  ctx.fill();
  const label = String(item.n);
  const size = item.size * (label.length > 2 ? 0.4 : 0.54);
  ctx.font = fontOf(size);
  ctx.textAlign = "center";
  ctx.textBaseline = "alphabetic";
  ctx.fillStyle = textOn(item.color);
  ctx.fillText(label, item.x, item.y + size * 0.36);
}

function drawPicture(ctx: Ctx, pictures: Images["pictures"], item: PictureItem): void {
  const picture = pictures.get(item.file);
  if (picture) {
    ctx.imageSmoothingQuality = "high";
    ctx.drawImage(picture, item.x, item.y, item.w, item.h);
    return;
  }
  // Its file is gone or can't be read: show where it was.
  ctx.fillStyle = "#d9d9de";
  ctx.fillRect(item.x, item.y, item.w, item.h);
}

/**
 * The squares of blurs that were drawn before. Making them is most of the work of a frame, and the
 * editor draws one with every move of the pointer. Only for the screen: finished pictures and
 * previews make them again from the image itself.
 */
export class BlurCache {
  private readonly made = new WeakMap<BlurItem, { image: ImageBitmap; below: readonly PictureItem[]; squares: OffscreenCanvas }>();

  /** Items never change in place, so the same ones on the same image give the same squares. */
  squares(item: BlurItem, image: ImageBitmap, below: readonly PictureItem[], make: () => OffscreenCanvas): OffscreenCanvas {
    const last = this.made.get(item);
    if (last && last.image === image && last.below.length === below.length && last.below.every((p, i) => p === below[i])) {
      return last.squares;
    }
    const squares = make();
    this.made.set(item, { image, below, squares });
    return squares;
  }
}

/** The black of a solid blur. */
const COVER = "#1f1f1f";

/**
 * Blurs a part of the image by averaging it in squares and smoothing those. The squares are what
 * counts: the detail inside each is gone from the result, not only hard to see. A solid one is a box
 * without anything of the image in it.
 */
function drawBlur(
  ctx: Ctx,
  images: Images,
  below: readonly PictureItem[],
  item: BlurItem,
  size: { w: number; h: number },
  { blurs, backdrop }: DrawOptions,
): void {
  const area = blurArea(item, size);
  if (!area) return;
  const { x, y, w, h } = area;
  if (item.fill === "solid") {
    ctx.save();
    ctx.fillStyle = COVER;
    ctx.fillRect(x, y, w, h);
    ctx.restore();
    return;
  }
  const columns = Math.max(1, Math.ceil(w / item.size));
  const rows = Math.max(1, Math.ceil(h / item.size));
  const make = () => {
    const small =
      below.length === 0
        ? blurSquares(images.image, area, columns, rows)
        : blurSquares(withPictures(images, below, area), { x: 0, y: 0, w, h }, columns, rows);
    if (backdrop) {
      const under = small.getContext("2d")!;
      under.globalCompositeOperation = "destination-over";
      under.fillStyle = backdrop;
      under.fillRect(0, 0, columns, rows);
    }
    return small;
  };
  const squares = blurs ? blurs.squares(item, images.image, below, make) : make();
  ctx.save();
  if (!backdrop) {
    // The squares take the place of what is there. Where the image is see-through they are too, and
    // drawn on top, they would leave it readable. Erasing and then adding has no seam at the edge.
    ctx.globalCompositeOperation = "destination-out";
    ctx.fillStyle = "#000000";
    ctx.fillRect(x, y, w, h);
    ctx.globalCompositeOperation = "lighter";
  }
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = "low";
  ctx.drawImage(squares, 0, 0, columns, rows, x, y, w, h);
  ctx.restore();
}

/** A part of the image with the pictures on it, which a blur has to hide as well. */
function withPictures({ image, pictures }: Images, below: readonly PictureItem[], area: Rect): OffscreenCanvas {
  const ctx = canvas2d(area.w, area.h);
  ctx.translate(-area.x, -area.y);
  ctx.drawImage(image, 0, 0);
  for (const item of below) {
    ctx.save();
    setShadow(ctx, item, 1);
    drawPicture(ctx, pictures, item);
    ctx.restore();
  }
  return ctx.canvas;
}

/** Halves the area until it is `columns` × `rows`. One big step would skip most of the pixels. */
function blurSquares(image: CanvasImageSource, area: Rect, columns: number, rows: number): OffscreenCanvas {
  let from: CanvasImageSource = image;
  let { x, y, w, h } = area;
  for (;;) {
    const nw = Math.max(columns, Math.ceil(w / 2));
    const nh = Math.max(rows, Math.ceil(h / 2));
    const ctx = canvas2d(nw, nh);
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = "medium";
    ctx.drawImage(from, x, y, w, h, 0, 0, nw, nh);
    if (nw === columns && nh === rows) return ctx.canvas;
    from = ctx.canvas;
    [x, y, w, h] = [0, 0, nw, nh];
  }
}

export interface DrawOptions {
  /** Canvas pixels per image pixel, for shadows. */
  scale: number;
  /** The item whose text is being typed: its text is in the text box over the canvas. */
  typing?: number | undefined;
  /** The color behind the image, if it is on one. Without it, see-through parts stay so. */
  backdrop?: string | undefined;
  /** Keeps blurs from being made again for every frame. */
  blurs?: BlurCache | undefined;
}

/** Draws the items, in image coordinates: the caller has set up the canvas for those. */
export function drawItems(
  ctx: Ctx,
  images: Images,
  size: { w: number; h: number },
  items: readonly Item[],
  options: DrawOptions,
): void {
  const { scale, typing } = options;
  const below = items.filter((item) => item.type === "picture");
  // In layers: blurs change the image and the pictures on it, not what is drawn over them.
  for (const item of items.toSorted((a, b) => layerOf(a) - layerOf(b))) {
    if (item.type === "blur") {
      drawBlur(ctx, images, below, item, size, options);
      continue;
    }
    ctx.save();
    setShadow(ctx, item, scale);
    const withText = item.id !== typing;
    switch (item.type) {
      case "arrow":
        drawArrow(ctx, item);
        break;
      case "line":
        drawLine(ctx, item);
        break;
      case "rect":
      case "ellipse":
        drawBox(ctx, item);
        break;
      case "pen":
      case "marker":
        drawStroke(ctx, item);
        break;
      case "text":
        drawText(ctx, item, scale, withText);
        break;
      case "callout":
        drawCallout(ctx, item, withText);
        break;
      case "step":
        drawStep(ctx, item);
        break;
      case "picture":
        drawPicture(ctx, images.pictures, item);
        break;
    }
    ctx.restore();
  }
}

/** The finished image: cropped, with everything on it. */
export function flatten(source: Pixels, images: Images, doc: Doc): Pixels {
  if (!doc.crop && doc.items.length === 0) return source; // as it was captured
  const area = visibleArea(doc, { w: source.width, h: source.height });
  // Drawn and read by the processor: the graphics card would only have to send it all back.
  const ctx = canvas2d(area.w, area.h, { willReadFrequently: true });
  ctx.putImageData(new ImageData(source.data, source.width, source.height), -area.x, -area.y);
  ctx.translate(-area.x, -area.y);
  drawItems(ctx, images, { w: source.width, h: source.height }, doc.items, { scale: 1 });
  return { width: area.w, height: area.h, data: ctx.getImageData(0, 0, area.w, area.h).data };
}

/** Same as `THUMB_WIDTH` and `THUMB_HEIGHT` in `library.rs`. */
const THUMB_WIDTH = 360;
const THUMB_HEIGHT = 240;

/** A small preview of the finished image. */
export function thumbnail(source: { w: number; h: number }, images: Images, doc: Doc): Pixels {
  const area = visibleArea(doc, source);
  const scale = Math.min(1, THUMB_WIDTH / area.w, THUMB_HEIGHT / area.h);
  const width = Math.max(1, Math.round(area.w * scale));
  const height = Math.max(1, Math.round(area.h * scale));
  const ctx = canvas2d(width, height);
  ctx.imageSmoothingQuality = "high";
  ctx.setTransform(scale, 0, 0, scale, -area.x * scale, -area.y * scale);
  ctx.drawImage(images.image, 0, 0);
  drawItems(ctx, images, source, doc.items, { scale });
  return { width, height, data: ctx.getImageData(0, 0, width, height).data };
}
