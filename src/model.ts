// What can be drawn on a capture, and the geometry of it: where an item is, whether the pointer
// is on it, and how it changes when dragged. Pure, without a canvas or a page, so it can be tested.
//
// Coordinates are pixels of the captured image. Items are never changed in place: every edit
// makes a new object, so undo only has to keep the old ones.

export type Fill = "none" | "tint" | "solid";
export type LineStyle = "solid" | "dash" | "dot" | "dot-dash" | "dash-dot-dot";

interface Common {
  id: number;
  color: string;
  shadow: boolean;
  /** Line width, text height or strength, depending on the type. In image pixels. */
  size: number;
}
export interface LineItem extends Common {
  type: "arrow" | "line";
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  lineStyle: LineStyle;
}
export interface BoxItem extends Common {
  type: "rect" | "ellipse";
  x: number;
  y: number;
  w: number;
  h: number;
  fill: Fill;
  lineStyle: LineStyle;
}
export interface StrokeItem extends Common {
  type: "pen" | "marker";
  /** x, y, x, y, … */
  points: readonly number[];
  lineStyle: LineStyle;
}
export interface TextItem extends Common {
  type: "text";
  /** Top left corner of the text. */
  x: number;
  y: number;
  text: string;
  /** "solid" puts the text on a colored box. */
  fill: Fill;
}
export interface CalloutItem extends Common {
  type: "callout";
  /** Middle of the bubble. */
  x: number;
  y: number;
  /** What it points at. */
  tx: number;
  ty: number;
  text: string;
}
export interface StepItem extends Common {
  type: "step";
  /** Middle of the circle. */
  x: number;
  y: number;
  n: number;
}
export interface BlurItem extends Common {
  type: "blur";
  x: number;
  y: number;
  w: number;
  h: number;
  /** "solid" covers the area with a black box instead of blurring it. */
  fill: Fill;
}
/** A picture that was put on a canvas. It has no color or size to choose. */
export interface PictureItem extends Common {
  type: "picture";
  x: number;
  y: number;
  w: number;
  h: number;
  /** Its file in the capture's folder (`add_picture` in `commands.rs`). */
  file: string;
}
export type Item = LineItem | BoxItem | StrokeItem | TextItem | CalloutItem | StepItem | BlurItem | PictureItem;
export type ItemType = Item["type"];
/** What a tool draws. */
export type DrawnType = Exclude<ItemType, "picture">;
export type Style = Pick<Common, "color" | "shadow" | "size"> & { fill: Fill; lineStyle: LineStyle };

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}
export interface Point {
  x: number;
  y: number;
}
export interface Size {
  w: number;
  h: number;
}

/** Everything done to a capture. The image itself never changes. */
export interface Doc {
  version: 1;
  /** The part of the image that is kept, or null for all of it. */
  crop: Rect | null;
  /** Bottom to top. */
  items: readonly Item[];
}

export const EMPTY_DOC: Doc = { version: 1, crop: null, items: [] };

/** How large a text of this height is. The real one needs a canvas (`render.ts`). */
export type Measure = (text: string, size: number) => Size;

/* ------------------------------------------------------------------ making items */

const MIN_BOX = 3;
/** Points of a freehand stroke closer than this to the last one add nothing. */
const MIN_STEP = 1.5;

/** How far the top of a text is above the pointer, so that the pointer is at its middle. */
const textRise = (size: number): number => size * 0.6;

/** A new item where the pointer went down. Dragging then shapes it (`reshape`). */
export function createItem(type: DrawnType, id: number, at: Point, style: Style, items: readonly Item[]): Item {
  const { x, y } = at;
  const { lineStyle } = style;
  const common = { id, color: style.color, shadow: style.shadow, size: style.size };
  switch (type) {
    case "arrow":
    case "line":
      return { ...common, type, x1: x, y1: y, x2: x, y2: y, lineStyle };
    case "rect":
    case "ellipse":
      return { ...common, type, x, y, w: 0, h: 0, fill: style.fill, lineStyle };
    case "blur":
      return { ...common, type, x, y, w: 0, h: 0, fill: style.fill };
    case "pen":
    case "marker":
      return { ...common, type, points: [x, y], lineStyle };
    case "text":
      return { ...common, type, x, y: y - textRise(style.size), text: "", fill: style.fill };
    case "callout":
      return { ...common, type, x, y, tx: x, ty: y, text: "" };
    case "step":
      return { ...common, type, x, y, n: nextStep(items) };
  }
}

/** Pictures look like they were pasted; only their shadow can be changed. */
const PICTURE_STYLE = { color: "#000000", shadow: false, size: 30 };
/** Smallest side of a picture. */
const MIN_PICTURE = 8;
/** How far a picture is moved so that it doesn't cover one of the same size. */
const CASCADE = 24;

/** A picture in the middle of what is visible, made smaller if it doesn't fit. */
export function placePicture(file: string, picture: Size, doc: Doc, image: Size): PictureItem {
  const area = visibleArea(doc, image);
  const scale = Math.min(1, area.w / picture.w, area.h / picture.h);
  const [w, h] = [Math.max(1, Math.round(picture.w * scale)), Math.max(1, Math.round(picture.h * scale))];
  // On whole pixels, so it stays as sharp as it was.
  let x = Math.round(area.x + (area.w - w) / 2);
  let y = Math.round(area.y + (area.h - h) / 2);
  while (doc.items.some((i) => i.type === "picture" && i.x === x && i.y === y)) {
    x += CASCADE;
    y += CASCADE;
  }
  return { ...PICTURE_STYLE, id: nextId(doc.items), type: "picture", x, y, w, h, file };
}

export function nextStep(items: readonly Item[]): number {
  return items.reduce((max, item) => (item.type === "step" ? Math.max(max, item.n) : max), 0) + 1;
}

export function nextId(items: readonly Item[]): number {
  return items.reduce((max, item) => Math.max(max, item.id), 0) + 1;
}

/**
 * `item` as it is while being drawn from `from` to `to`. Shift keeps shapes even and lines straight.
 * It is called with its own result for every move of the pointer, so what it changes can't depend on
 * where the item is by now.
 */
export function reshape(item: Item, from: Point, to: Point, even: boolean): Item {
  switch (item.type) {
    case "arrow":
    case "line": {
      const end = even ? snapAngle(from, to) : to;
      return { ...item, x2: end.x, y2: end.y };
    }
    case "rect":
    case "ellipse":
    case "blur":
      return { ...item, ...boxBetween(from, even ? squareCorner(from, to) : to) };
    case "pen":
    case "marker":
      if (even) {
        const end = snapAngle(from, to);
        return { ...item, points: [from.x, from.y, end.x, end.y] };
      }
      return addPoint(item, to);
    case "callout":
    case "step":
      return { ...item, x: to.x, y: to.y };
    case "text":
      return { ...item, x: to.x, y: to.y - textRise(item.size) };
    case "picture":
      return item; // no tool draws one
  }
}

function addPoint(item: StrokeItem, p: Point): StrokeItem {
  const [x, y] = [item.points.at(-2) ?? 0, item.points.at(-1) ?? 0];
  return Math.hypot(p.x - x, p.y - y) < MIN_STEP ? item : { ...item, points: item.points.concat(p.x, p.y) };
}

/** Whether a finished drag made something worth keeping, rather than a click with a shaky hand. */
export function isWorthKeeping(item: Item): boolean {
  switch (item.type) {
    case "arrow":
    case "line":
      return Math.hypot(item.x2 - item.x1, item.y2 - item.y1) >= MIN_BOX;
    case "rect":
    case "ellipse":
    case "blur":
      return item.w >= MIN_BOX && item.h >= MIN_BOX;
    case "pen":
    case "marker":
      return item.points.length >= 4;
    case "text":
    case "callout":
      return item.text.trim() !== "";
    case "step":
    case "picture":
      return true;
  }
}

/* ------------------------------------------------------------------ geometry */

export function boxBetween(a: Point, b: Point): Rect {
  return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), w: Math.abs(a.x - b.x), h: Math.abs(a.y - b.y) };
}

/** `to`, moved so that the box from `from` is a square. */
function squareCorner(from: Point, to: Point): Point {
  const side = Math.max(Math.abs(to.x - from.x), Math.abs(to.y - from.y));
  return { x: from.x + side * (to.x < from.x ? -1 : 1), y: from.y + side * (to.y < from.y ? -1 : 1) };
}

/** `to`, turned around `from` to the nearest multiple of 45°. */
export function snapAngle(from: Point, to: Point): Point {
  const length = Math.hypot(to.x - from.x, to.y - from.y);
  const step = Math.PI / 4;
  const angle = Math.round(Math.atan2(to.y - from.y, to.x - from.x) / step) * step;
  return { x: from.x + length * Math.cos(angle), y: from.y + length * Math.sin(angle) };
}

export function translate<T extends Item>(item: T, dx: number, dy: number): T;
export function translate(item: Item, dx: number, dy: number): Item {
  switch (item.type) {
    case "arrow":
    case "line":
      return { ...item, x1: item.x1 + dx, y1: item.y1 + dy, x2: item.x2 + dx, y2: item.y2 + dy };
    case "pen":
    case "marker":
      return { ...item, points: item.points.map((v, i) => v + (i % 2 === 0 ? dx : dy)) };
    case "callout":
      return { ...item, x: item.x + dx, y: item.y + dy, tx: item.tx + dx, ty: item.ty + dy };
    default:
      return { ...item, x: item.x + dx, y: item.y + dy };
  }
}

/** Space around a text on its box, and inside a callout's bubble. */
export function textPadding(item: TextItem | CalloutItem): Size {
  if (item.type === "callout") return { w: item.size * 0.6, h: item.size * 0.4 };
  return item.fill === "solid" ? { w: item.size * 0.4, h: item.size * 0.2 } : { w: 0, h: 0 };
}

/** The box a text or a callout's bubble fills. */
export function textBox(item: TextItem | CalloutItem, measure: Measure): Rect {
  const pad = textPadding(item);
  const text = measure(item.text, item.size);
  const w = text.w + 2 * pad.w;
  const h = text.h + 2 * pad.h;
  if (item.type === "text") return { x: item.x - pad.w, y: item.y - pad.h, w, h };
  const wide = Math.max(w, item.size * 2.4);
  return { x: item.x - wide / 2, y: item.y - h / 2, w: wide, h };
}

/** The rectangle around an item, without its line width. */
export function boundsOf(item: Item, measure: Measure): Rect {
  switch (item.type) {
    case "arrow":
    case "line":
      return boxBetween({ x: item.x1, y: item.y1 }, { x: item.x2, y: item.y2 });
    case "rect":
    case "ellipse":
    case "blur":
    case "picture":
      return { x: item.x, y: item.y, w: item.w, h: item.h };
    case "pen":
    case "marker":
      return strokeBounds(item);
    case "text":
    case "callout":
      return textBox(item, measure);
    case "step":
      return { x: item.x - item.size / 2, y: item.y - item.size / 2, w: item.size, h: item.size };
  }
}

/** Items are never changed in place, so the box of a stroke is found once: the pointer asks for it on every move. */
const STROKE_BOUNDS = new WeakMap<StrokeItem, Rect>();

function strokeBounds(item: StrokeItem): Rect {
  let box = STROKE_BOUNDS.get(item);
  if (!box) {
    let [left, top, right, bottom] = [Infinity, Infinity, -Infinity, -Infinity];
    const { points } = item;
    for (let i = 0; i + 1 < points.length; i += 2) {
      const [x, y] = [points[i]!, points[i + 1]!];
      left = Math.min(left, x);
      top = Math.min(top, y);
      right = Math.max(right, x);
      bottom = Math.max(bottom, y);
    }
    box = boxBetween({ x: left, y: top }, { x: right, y: bottom });
    STROKE_BOUNDS.set(item, box);
  }
  return { ...box };
}

function inside(r: Rect, p: Point, margin = 0): boolean {
  return p.x >= r.x - margin && p.x <= r.x + r.w + margin && p.y >= r.y - margin && p.y <= r.y + r.h + margin;
}

export function distanceToSegment(p: Point, x1: number, y1: number, x2: number, y2: number): number {
  const [dx, dy] = [x2 - x1, y2 - y1];
  const length2 = dx * dx + dy * dy;
  const t = length2 === 0 ? 0 : Math.min(1, Math.max(0, ((p.x - x1) * dx + (p.y - y1) * dy) / length2));
  return Math.hypot(p.x - x1 - t * dx, p.y - y1 - t * dy);
}

/**
 * Whether the pointer is on an item. `slack` is how far off it may be, so that thin lines can be
 * caught. A shape without a fill is only its outline: what is inside it stays reachable.
 */
export function isOn(item: Item, p: Point, slack: number, measure: Measure): boolean {
  switch (item.type) {
    case "arrow":
    case "line":
      return distanceToSegment(p, item.x1, item.y1, item.x2, item.y2) <= item.size + slack;
    case "pen":
    case "marker": {
      const reach = item.size / 2 + slack;
      // Far from all of it: no need to look at each part.
      if (!inside(strokeBounds(item), p, reach)) return false;
      const { points } = item;
      for (let i = 0; i + 1 < points.length; i += 2) {
        const [x, y] = [points[i]!, points[i + 1]!];
        if (distanceToSegment(p, x, y, points[i + 2] ?? x, points[i + 3] ?? y) <= reach) return true;
      }
      return false;
    }
    case "rect": {
      const reach = item.size / 2 + slack;
      if (!inside(item, p, reach)) return false;
      return item.fill !== "none" || !inside(item, p, -reach);
    }
    case "ellipse": {
      const reach = item.size / 2 + slack;
      const [rx, ry] = [item.w / 2, item.h / 2];
      const from = (margin: number) => {
        if (rx + margin <= 0 || ry + margin <= 0) return Infinity;
        return Math.hypot((p.x - item.x - rx) / (rx + margin), (p.y - item.y - ry) / (ry + margin));
      };
      return from(reach) <= 1 && (item.fill !== "none" || from(-reach) >= 1);
    }
    case "callout":
      return (
        inside(textBox(item, measure), p, slack) ||
        distanceToSegment(p, item.x, item.y, item.tx, item.ty) <= item.size * 0.3 + slack
      );
    case "step":
      return Math.hypot(p.x - item.x, p.y - item.y) <= item.size / 2 + slack;
    case "text":
    case "blur":
    case "picture":
      return inside(boundsOf(item, measure), p, slack);
  }
}

/**
 * Items are drawn in layers, whatever their order: pictures, then blurs, so that they hide what is
 * on the pictures too, and then everything else. A solid blur is above the others: they show the
 * image they hide, only blurred, and would take the place of its black.
 */
export type Layer = 0 | 1 | 2 | 3;
export function layerOf(item: Item): Layer {
  if (item.type === "picture") return 0;
  if (item.type === "blur") return item.fill === "solid" ? 2 : 1;
  return 3;
}

/** The topmost item under the pointer. */
export function itemAt(items: readonly Item[], p: Point, slack: number, measure: Measure): Item | null {
  const found = items.filter((item) => isOn(item, p, slack, measure));
  const top = found.reduce((max, item) => Math.max(max, layerOf(item)), 0);
  return found.findLast((item) => layerOf(item) === top) ?? null;
}

/** The items that are inside `area` as a whole: a frame around others isn't taken along with them. */
export function itemsWithin(items: readonly Item[], area: Rect, measure: Measure): Item[] {
  return items.filter((item) => {
    const { x, y, w, h } = boundsOf(item, measure);
    return inside(area, { x, y }) && inside(area, { x: x + w, y: y + h });
  });
}

/**
 * The part of the image that a blur hides, or null if it is beside it. In whole pixels: one that is
 * covered in part would keep some of what it shows.
 */
export function blurArea(item: BlurItem, image: Size): Rect | null {
  const x = Math.max(0, Math.floor(item.x));
  const y = Math.max(0, Math.floor(item.y));
  const w = Math.min(image.w, Math.ceil(item.x + item.w)) - x;
  const h = Math.min(image.h, Math.ceil(item.y + item.h)) - y;
  return w < 1 || h < 1 ? null : { x, y, w, h };
}

/* ------------------------------------------------------------------ handles */

export type HandleName = "nw" | "n" | "ne" | "e" | "se" | "s" | "sw" | "w" | "start" | "end" | "tip" | "scale";
export interface Handle extends Point {
  name: HandleName;
}

export function boxHandles(r: Rect): Handle[] {
  const [l, m, rt] = [r.x, r.x + r.w / 2, r.x + r.w];
  const [t, c, b] = [r.y, r.y + r.h / 2, r.y + r.h];
  return [
    { name: "nw", x: l, y: t },
    { name: "n", x: m, y: t },
    { name: "ne", x: rt, y: t },
    { name: "e", x: rt, y: c },
    { name: "se", x: rt, y: b },
    { name: "s", x: m, y: b },
    { name: "sw", x: l, y: b },
    { name: "w", x: l, y: c },
  ];
}

/** Where a selected item can be taken hold of. */
export function handlesOf(item: Item, measure: Measure): Handle[] {
  switch (item.type) {
    case "arrow":
    case "line":
      return [
        { name: "start", x: item.x1, y: item.y1 },
        { name: "end", x: item.x2, y: item.y2 },
      ];
    case "rect":
    case "ellipse":
    case "blur":
      return boxHandles(item);
    case "picture":
      // Only the corners: pulled by a side, it would be distorted.
      return boxHandles(item).filter((h) => h.name.length === 2);
    case "pen":
    case "marker":
      return [];
    case "text":
    case "callout":
    case "step": {
      const r = boundsOf(item, measure);
      const scale: Handle = { name: "scale", x: r.x + r.w, y: r.y + r.h };
      return item.type === "callout" ? [{ name: "tip", x: item.tx, y: item.ty }, scale] : [scale];
    }
  }
}

/** `r` with one side or corner moved to `to`. Past the opposite side it turns inside out. */
export function resizeBox(r: Rect, handle: HandleName, to: Point, even = false): Rect {
  let [l, t, rt, b] = [r.x, r.y, r.x + r.w, r.y + r.h];
  const corner = handle.length === 2;
  if (even && corner) {
    const fixed = { x: handle.includes("w") ? rt : l, y: handle.includes("n") ? b : t };
    return boxBetween(fixed, squareCorner(fixed, to));
  }
  if (handle.includes("w")) l = to.x;
  if (handle.includes("e")) rt = to.x;
  if (handle.includes("n")) t = to.y;
  if (handle.includes("s")) b = to.y;
  return boxBetween({ x: l, y: t }, { x: rt, y: b });
}

/** `r` with a corner moved toward `to`, keeping its shape. The opposite corner stays. */
function scaleBox(r: Rect, corner: HandleName, to: Point): Rect {
  const [west, north] = [corner.includes("w"), corner.includes("n")];
  const fixed = { x: west ? r.x + r.w : r.x, y: north ? r.y + r.h : r.y };
  const wide = ((to.x - fixed.x) * (west ? -1 : 1)) / r.w;
  const high = ((to.y - fixed.y) * (north ? -1 : 1)) / r.h;
  const scale = Math.max(wide, high, MIN_PICTURE / Math.min(r.w, r.h));
  const [w, h] = [r.w * scale, r.h * scale];
  return { x: west ? fixed.x - w : fixed.x, y: north ? fixed.y - h : fixed.y, w, h };
}

/** `item` with one of its handles dragged to `to`. */
export function dragHandle(item: Item, handle: HandleName, to: Point, even: boolean, measure: Measure): Item {
  switch (item.type) {
    case "arrow":
    case "line": {
      const [start, end] = [
        { x: item.x1, y: item.y1 },
        { x: item.x2, y: item.y2 },
      ];
      if (handle === "start") {
        const p = even ? snapAngle(end, to) : to;
        return { ...item, x1: p.x, y1: p.y };
      }
      const p = even ? snapAngle(start, to) : to;
      return { ...item, x2: p.x, y2: p.y };
    }
    case "rect":
    case "ellipse":
    case "blur":
      return { ...item, ...resizeBox(item, handle, to, even) };
    case "picture":
      return { ...item, ...scaleBox(item, handle, to) };
    case "text":
    case "callout":
    case "step": {
      if (handle === "tip" && item.type === "callout") return { ...item, tx: to.x, ty: to.y };
      // The height follows the pointer; the text stays where it starts (or its middle).
      const r = boundsOf(item, measure);
      const anchored = item.type === "text";
      const before = anchored ? r.h : r.h / 2;
      const after = to.y - (anchored ? r.y : r.y + r.h / 2);
      const [min, max] = SIZE_RANGE[item.type];
      const size = Math.min(max, Math.max(min, Math.round((item.size * after) / before)));
      return { ...item, size };
    }
    default:
      return item;
  }
}

/* ------------------------------------------------------------------ styles */

/** Smallest and largest `size` of each type. */
export const SIZE_RANGE: Record<DrawnType, readonly [number, number]> = {
  arrow: [2, 40],
  line: [1, 40],
  rect: [1, 40],
  ellipse: [1, 40],
  pen: [1, 40],
  marker: [8, 80],
  text: [10, 160],
  callout: [10, 120],
  step: [20, 160],
  blur: [6, 48],
};

export function hasFill(type: ItemType): type is "rect" | "ellipse" | "text" | "blur" {
  return type === "rect" || type === "ellipse" || type === "text" || type === "blur";
}
export const hasLineStyle = (type: ItemType): boolean => ["arrow", "line", "rect", "ellipse", "pen", "marker"].includes(type);
export const hasColor = (type: ItemType): boolean => type !== "blur" && type !== "picture";
export const hasShadow = (type: ItemType): boolean => type !== "blur" && type !== "marker";

/** The dashes of each line style and the gaps after them, in line widths. */
export const DASHES: Record<LineStyle, readonly number[]> = {
  solid: [],
  dash: [2, 1],
  dot: [1, 1],
  "dot-dash": [1, 1, 2, 1],
  "dash-dot-dot": [2, 1, 1, 1, 1, 1],
};
export const isLineStyle = (v: unknown): v is LineStyle => typeof v === "string" && Object.hasOwn(DASHES, v);

/** The dashes and gaps of a line, in pixels; none for a solid one. Below two pixels they would blur into gray. */
export const dashesOf = (lineStyle: LineStyle, size: number): number[] => DASHES[lineStyle].map((d) => d * Math.max(2, size));

/**
 * All dashes and gaps along a line of this length. They are stretched a little, so that it ends with
 * a whole dash, or a `closed` one with the whole gap before its first dash.
 */
export function dashesAlong(lineStyle: LineStyle, size: number, length: number, closed = false): number[] {
  const dashes = dashesOf(lineStyle, size);
  if (dashes.length === 0) return [];
  const all = dashes.reduce((sum, d) => sum + d, 0);
  const rest = closed ? 0 : dashes.at(-1)!;
  const times = Math.max(1, Math.round((length + rest) / all));
  const scale = length / (times * all - rest);
  return Array.from({ length: times }, () => dashes.map((d) => d * scale)).flat();
}

/** The length around an ellipse: Ramanujan's approximation, at most 0.04% off. */
function ellipseLength(a: number, b: number): number {
  const h = a + b === 0 ? 0 : ((a - b) / (a + b)) ** 2;
  return Math.PI * (a + b) * (1 + (3 * h) / (10 + Math.sqrt(4 - 3 * h)));
}

/**
 * The dashes around a shape, and how far into them its outline starts. On a canvas, that is where
 * the top left corner ends, or at the right of an ellipse. Every side of a box, from the middle of
 * one corner to the next, has a whole number of them and starts in the middle of a dash. So no
 * corner is missing.
 */
export function outlineDashes(item: BoxItem, radius: number): { dashes: number[]; offset: number } {
  if (item.lineStyle === "solid") return { dashes: [], offset: 0 };
  const along = (length: number) => dashesAlong(item.lineStyle, item.size, length, true);
  if (item.type === "ellipse") return { dashes: along(ellipseLength(item.w / 2, item.h / 2)), offset: 0 };
  const corner = (radius * Math.PI) / 2;
  const [a = 0, ...across] = along(item.w - 2 * radius + corner);
  const [b = 0, ...down] = along(item.h - 2 * radius + corner);
  const first = (a + b) / 2; // Half from each of the sides that meet there.
  return { dashes: [first, ...across, first, ...down, first, ...across, first, ...down], offset: (corner + b) / 2 };
}

export function styleOf(item: Item): Style {
  const { color, shadow, size } = item;
  return {
    color,
    shadow,
    size,
    fill: "fill" in item ? item.fill : "none",
    lineStyle: "lineStyle" in item ? item.lineStyle : "solid",
  };
}

/** `item` with the parts of `change` that its type has. */
export function withStyle(item: Item, change: Partial<Style>): Item {
  const { size = item.size, color, shadow, fill, lineStyle } = change;
  return {
    ...item,
    size,
    color: color !== undefined && hasColor(item.type) ? color : item.color,
    shadow: shadow !== undefined && hasShadow(item.type) ? shadow : item.shadow,
    ...(fill !== undefined && "fill" in item ? { fill } : {}),
    ...(lineStyle !== undefined && "lineStyle" in item ? { lineStyle } : {}),
  } as Item;
}

/** What several items have in common: their types, and how they look. */
export function sharedStyle(items: readonly [Item, ...Item[]]): { types: ItemType[]; style: Style } {
  const types = [...new Set(items.map((i) => i.type))];
  const colors = new Set(items.filter((i) => hasColor(i.type)).map((i) => i.color.toLowerCase()));
  const style = {
    ...styleOf(items[0]),
    // Empty: they differ.
    color: colors.size > 1 ? "" : ([...colors][0] ?? items[0].color),
    shadow: items.every((i) => i.shadow || !hasShadow(i.type)),
  };
  return { types, style };
}

/* ------------------------------------------------------------------ documents */

export function replaceItems(doc: Doc, changed: readonly Item[]): Doc {
  const byId = new Map(changed.map((i) => [i.id, i]));
  return { ...doc, items: doc.items.map((i) => byId.get(i.id) ?? i) };
}

/** Without the items with these ids. The steps after a removed one move up, so that no number is missing. */
export function removeItems(doc: Doc, ids: readonly number[]): Doc {
  const items = doc.items.filter((i) => !ids.includes(i.id));
  const numbers = (of: readonly Item[]) => new Set(of.flatMap((i) => (i.type === "step" ? [i.n] : [])));
  const left = numbers(items);
  const gone = [...numbers(doc.items)].filter((n) => !left.has(n));
  if (gone.length === 0) return { ...doc, items };
  const moveUp = (item: Item) => (item.type === "step" ? { ...item, n: item.n - gone.filter((n) => n < item.n).length } : item);
  return { ...doc, items: items.map(moveUp) };
}

/** Adds copies of `items` on top, `by` further right and down. They may be gone from `doc` by now. */
export function addCopies(doc: Doc, items: readonly Item[], by: number): { doc: Doc; copies: Item[] } {
  const first = nextId(doc.items);
  const copies = items.map((item, n) => ({ ...translate(item, by, by), id: first + n }));
  return { doc: { ...doc, items: [...doc.items, ...copies] }, copies };
}

/** Moves items above or below all others. Among themselves they keep their order. */
export function restack(doc: Doc, ids: readonly number[], to: "front" | "back"): Doc {
  const moved = doc.items.filter((i) => ids.includes(i.id));
  const others = doc.items.filter((i) => !ids.includes(i.id));
  return { ...doc, items: to === "front" ? [...others, ...moved] : [...moved, ...others] };
}

/** `crop` in whole pixels inside the image, or null if that is all of it (or nothing). */
export function normalizeCrop(crop: Rect, image: Size): Rect | null {
  const clamp = (v: number, max: number) => Math.min(max, Math.max(0, Math.round(v)));
  const [l, t] = [clamp(crop.x, image.w), clamp(crop.y, image.h)];
  const [r, b] = [clamp(crop.x + crop.w, image.w), clamp(crop.y + crop.h, image.h)];
  if (r - l < 1 || b - t < 1) return null;
  if (l === 0 && t === 0 && r === image.w && b === image.h) return null;
  return { x: l, y: t, w: r - l, h: b - t };
}

export function visibleArea(doc: Doc, image: Size): Rect {
  return doc.crop ?? { x: 0, y: 0, w: image.w, h: image.h };
}

const num = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
/** No picture is this large. Further out, an item is broken, and drawing its dashes could take all the memory. */
const FARTHEST = 1e6;
const place = (v: unknown): v is number => num(v) && Math.abs(v) <= FARTHEST;
const COLOR = /^#[0-9a-f]{6}$/i;

/** The files of the pictures on a capture. */
export function pictureFiles(doc: Doc): string[] {
  return [...new Set(doc.items.flatMap((i) => (i.type === "picture" ? [i.file] : [])))];
}

/**
 * The edits saved with a capture. The file can be from another version or damaged, so anything
 * that isn't a complete item is left out; the rest still shows.
 */
export function parseDoc(json: string | null, image: Size): Doc {
  if (json === null) return EMPTY_DOC;
  let raw: { crop?: unknown; items?: unknown } | null;
  try {
    raw = JSON.parse(json) as typeof raw;
  } catch {
    return EMPTY_DOC;
  }
  const items: Item[] = [];
  for (const value of Array.isArray(raw?.items) ? raw.items : []) {
    const item = parseItem(value);
    if (item && !items.some((i) => i.id === item.id)) items.push(item);
  }
  const c = raw?.crop as Rect | null | undefined;
  const crop = c && num(c.x) && num(c.y) && num(c.w) && num(c.h) ? normalizeCrop(c, image) : null;
  return { version: 1, crop, items };
}

/**
 * Whether `parseDoc` could read all of `json`. If not, a blur or the crop may be missing, and the
 * picture would show what the user hid.
 */
export function isComplete(json: string | null, doc: Doc): boolean {
  if (json === null) return true;
  try {
    const raw = JSON.parse(json) as { crop?: unknown; items?: unknown };
    return Array.isArray(raw.items) && raw.items.length === doc.items.length && !raw.crop === !doc.crop;
  } catch {
    return false;
  }
}

const NUMBERS: Record<ItemType, readonly string[]> = {
  arrow: ["x1", "y1", "x2", "y2"],
  line: ["x1", "y1", "x2", "y2"],
  rect: ["x", "y", "w", "h"],
  ellipse: ["x", "y", "w", "h"],
  blur: ["x", "y", "w", "h"],
  pen: [],
  marker: [],
  text: ["x", "y"],
  callout: ["x", "y", "tx", "ty"],
  step: ["x", "y", "n"],
  picture: ["x", "y", "w", "h"],
};
/** Same as `is_picture` in `library.rs`. */
const PICTURE_FILE = /^picture-\d{1,3}\.png$/;

function parseItem(value: unknown): Item | null {
  if (typeof value !== "object" || value === null) return null;
  const v = value as Record<string, unknown>;
  if (typeof v.type !== "string") return null;
  const type = v.type as ItemType;
  const numbers = Object.hasOwn(NUMBERS, type) ? NUMBERS[type] : null;
  if (!numbers || !numbers.every((key) => place(v[key]))) return null;
  if (!num(v.id) || !num(v.size) || typeof v.color !== "string" || !COLOR.test(v.color)) return null;
  if ((type === "text" || type === "callout") && typeof v.text !== "string") return null;
  if (type === "pen" || type === "marker") {
    const p = v.points;
    if (!Array.isArray(p) || p.length < 4 || p.length % 2 !== 0 || !p.every(place)) return null;
  }
  // Only what was checked: a fill or a line style of a type that has none would reach the panel as it is.
  const { fill: _fill, lineStyle: _lineStyle, ...known } = v;
  if (type === "picture") {
    if (typeof v.file !== "string" || !PICTURE_FILE.test(v.file) || !((v.w as number) > 0 && (v.h as number) > 0)) return null;
    return { ...known, ...PICTURE_STYLE, shadow: v.shadow === true } as Item;
  }
  const [min, max] = SIZE_RANGE[type];
  const fill = v.fill === "tint" || v.fill === "solid" ? v.fill : "none";
  // Drawings from older versions have no line style.
  const lineStyle = isLineStyle(v.lineStyle) ? v.lineStyle : "solid";
  return {
    ...known,
    size: Math.min(max, Math.max(min, v.size)),
    shadow: v.shadow === true,
    ...(hasFill(type) ? { fill } : {}),
    ...(hasLineStyle(type) ? { lineStyle } : {}),
  } as Item;
}
