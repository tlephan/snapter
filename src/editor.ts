// The canvas: shows the open capture and turns what the pointer and keys do into edits. It knows
// nothing about files or the rest of the window; `app.ts` listens to its events.

import { History } from "./history";
import {
  EMPTY_DOC,
  boundsOf,
  boxBetween,
  boxHandles,
  createItem,
  dragHandle,
  duplicateItems,
  handlesOf,
  isWorthKeeping,
  itemAt,
  itemsWithin,
  nextId,
  normalizeCrop,
  placePicture,
  removeItems,
  replaceItems,
  resizeBox,
  reshape,
  restack,
  sharedStyle,
  textBox,
  textPadding,
  translate,
  visibleArea,
  withStyle,
  type CalloutItem,
  type Doc,
  type Handle,
  type HandleName,
  type Item,
  type ItemType,
  type Point,
  type Rect,
  type Size,
  type Style,
  type TextItem,
} from "./model";
import { BlurCache, LINE_HEIGHT, drawItems, flatten, measure, textOn, type Images } from "./render";
import type { Styles, ToolName } from "./tools";
import type { Pixels } from "./types";
import { View } from "./view";

export interface EditorEvents {
  /** The capture was edited (also by undo and redo). */
  onEdit: () => void;
  /** Something the toolbar or the panel shows changed: tool, selection, style, zoom. */
  onChange: () => void;
  onStyles: () => void;
}

/** What the panel is about. */
export interface Subject {
  /** How many items are selected. None: it is what the tool draws next. */
  count: number;
  types: ItemType[];
  /** Of all of them. The color is empty if theirs differ. */
  style: Style;
}

type Action =
  | { kind: "pan"; from: Point }
  /** `before` are the ids that stay selected if it turns out to be a click. */
  | { kind: "draw"; from: Point; item: Item; before: readonly number[] }
  /** `clicked` are the ids to select if nothing moves. */
  | { kind: "move"; from: Point; items: readonly Item[]; clicked: readonly number[]; moved: boolean }
  /** A frame around what to select, besides `before`. */
  | { kind: "select"; from: Point; to: Point; before: readonly number[] }
  | { kind: "handle"; item: Item; handle: HandleName }
  | { kind: "crop"; from: Point; start: Rect; handle: HandleName | "move" | "new" };

interface Typing {
  item: TextItem | CalloutItem;
  isNew: boolean;
}

/** Behind the picture, where it is see-through. */
const PAPER = "#ffffff";
/** In CSS pixels. */
const HANDLE = 5;
const REACH = 9;
/** Grid lines are at least this far apart. */
const GRID = 48;

const CURSORS: Partial<Record<HandleName, string>> = {
  nw: "nwse-resize",
  se: "nwse-resize",
  ne: "nesw-resize",
  sw: "nesw-resize",
  n: "ns-resize",
  s: "ns-resize",
  e: "ew-resize",
  w: "ew-resize",
  scale: "nwse-resize",
};

export function closeImages({ image, pictures }: Images): void {
  image.close();
  for (const picture of pictures.values()) picture.close();
}

export class Editor {
  tool: ToolName = "arrow";
  private source: Pixels | null = null;
  private images: Images | null = null;
  private history = new History<Doc>(EMPTY_DOC);
  /** Ids. Some may be gone after an undo. */
  private selected: readonly number[] = [];
  private action: Action | null = null;
  private typing: Typing | null = null;
  /** The crop frame while the crop tool is on. */
  private cropping: Rect | null = null;
  private spaceDown = false;
  private grid = false;
  private readonly view = new View();
  private readonly ctx: CanvasRenderingContext2D;
  private frameRequest = 0;
  private blurs = new BlurCache();
  private accent = "#6b4de6";
  private backdrop = "#e9e9e9";

  constructor(
    private readonly canvas: HTMLCanvasElement,
    private readonly textBoxEl: HTMLTextAreaElement,
    public styles: Styles,
    private readonly events: EditorEvents,
  ) {
    this.ctx = canvas.getContext("2d", { alpha: false })!;
    new ResizeObserver(() => this.resize()).observe(canvas);
    canvas.addEventListener("pointerdown", (e) => this.onDown(e));
    canvas.addEventListener("pointermove", (e) => this.onMove(e));
    canvas.addEventListener("pointerup", (e) => this.onUp(e));
    canvas.addEventListener("pointercancel", () => this.abandon());
    canvas.addEventListener("dblclick", (e) => this.onDoubleClick(e));
    canvas.addEventListener("wheel", (e) => this.onWheel(e), { passive: false });
    // The graphics card was reset, and everything kept on it is gone.
    canvas.addEventListener("contextrestored", () => {
      this.blurs = new BlurCache();
      this.redraw();
    });
    textBoxEl.addEventListener("input", () => this.onType());
    textBoxEl.addEventListener("blur", () => this.endTyping());
    textBoxEl.addEventListener("keydown", (e) => {
      if (e.key === "Escape" || (e.key === "Enter" && (e.ctrlKey || e.metaKey))) {
        e.preventDefault();
        this.endTyping();
      }
      e.stopPropagation();
    });
    this.readTheme();
  }

  /* ---------------------------------------------------------------- state */

  get isOpen(): boolean {
    return this.source !== null;
  }
  get doc(): Doc {
    return this.history.current;
  }
  get imageSize(): Size {
    return { w: this.source?.width ?? 0, h: this.source?.height ?? 0 };
  }
  /** What `render.ts` draws on, for previews. */
  get drawnOn(): Images | null {
    return this.images;
  }
  /** Size of the result: what copying or saving gives. */
  get outputSize(): Size {
    const { w, h } = visibleArea(this.doc, this.imageSize);
    return { w, h };
  }
  get canUndo(): boolean {
    return this.history.canUndo;
  }
  get canRedo(): boolean {
    return this.history.canRedo;
  }
  get zoom(): number {
    return this.view.scale;
  }
  get cropSize(): Size | null {
    const crop = this.cropping && normalizeCrop(this.cropping, this.imageSize);
    return this.cropping ? (crop ?? this.imageSize) : null;
  }

  /** The selected items, bottom to top. */
  get selection(): Item[] {
    return this.live.items.filter((i) => this.selected.includes(i.id));
  }

  /** What the panel is about: the selected items, or what the tool draws next. */
  get subject(): Subject | null {
    const [first, ...others] = this.selection;
    if (first) return { count: 1 + others.length, ...sharedStyle([first, ...others]) };
    if (this.tool === "select" || this.tool === "crop") return null;
    return { count: 0, types: [this.tool], style: this.styles[this.tool] };
  }

  /** The document with what is being dragged or typed right now. */
  private get live(): Doc {
    const { doc, action } = this;
    if (action?.kind === "move") return replaceItems(doc, action.items);
    const item = this.typing?.item ?? (action?.kind === "draw" || action?.kind === "handle" ? action.item : null);
    if (!item) return doc;
    return doc.items.some((i) => i.id === item.id) ? replaceItems(doc, [item]) : { ...doc, items: [...doc.items, item] };
  }

  /* ---------------------------------------------------------------- opening */

  open(source: Pixels, images: Images, doc: Doc): void {
    this.reset();
    this.releaseImages();
    this.source = source;
    this.images = images;
    this.history = new History(doc);
    this.view.show(visibleArea(doc, this.imageSize), true);
    // At once rather than with the next frame: a hidden window doesn't get any.
    this.resize();
    this.events.onChange();
  }

  close(): void {
    this.reset();
    this.releaseImages();
    this.source = null;
    this.images = null;
    this.history = new History(EMPTY_DOC);
    this.redraw();
    this.events.onChange();
  }

  /** Frees the images' memory, but not at once: a save may still draw a preview from them. */
  private releaseImages(): void {
    const { images } = this;
    if (images) setTimeout(() => closeImages(images), 5000);
  }

  private reset(): void {
    this.typing = null;
    this.textBoxEl.hidden = true;
    this.action = null;
    this.selected = [];
    this.cropping = null;
    if (this.tool === "crop") this.tool = "select";
  }

  /** The finished image, for the clipboard or a file. */
  render(): Pixels | null {
    this.endTyping();
    return this.peek();
  }

  /** The finished image as it is now, without ending what the user is typing. */
  peek(): Pixels | null {
    return this.source && this.images ? flatten(this.source, this.images, this.doc) : null;
  }

  /* ---------------------------------------------------------------- edits */

  private commit(doc: Doc, mergeKey = ""): void {
    this.history.push(doc, mergeKey);
    this.edited();
  }

  private edited(): void {
    if (!this.cropping) this.view.show(visibleArea(this.doc, this.imageSize), false);
    this.redraw();
    this.events.onEdit();
    this.events.onChange();
  }

  undo(): void {
    this.endTyping();
    this.abandon();
    if (this.history.undo()) this.edited();
  }

  redo(): void {
    this.endTyping();
    this.abandon();
    if (this.history.redo()) this.edited();
  }

  setTool(tool: ToolName): void {
    this.endTyping();
    if (tool === this.tool && tool !== "crop") return;
    if (this.tool === "crop" && tool !== "crop") this.endCrop(false);
    this.tool = tool;
    this.selected = [];
    if (tool === "crop" && this.source) {
      // All of the image, so a crop can be made larger again.
      this.cropping = visibleArea(this.doc, this.imageSize);
      this.view.show({ x: 0, y: 0, ...this.imageSize }, true);
    }
    this.canvas.style.cursor = this.cursorFor(tool);
    this.redraw();
    this.events.onChange();
  }

  /**
   * Changes the selected items, or how the tool draws from now on. Both, in fact: the next one looks
   * the same. Only a mix of types leaves the tools as they are.
   */
  setStyle(change: Partial<Style>): void {
    const [type, ...others] = this.subject?.types ?? [];
    if (!type) return;
    // A picture isn't drawn by a tool.
    if (others.length === 0 && type !== "picture") {
      this.styles = { ...this.styles, [type]: { ...this.styles[type], ...change } };
      this.events.onStyles();
    }
    if (this.typing) {
      this.typing.item = withStyle(this.typing.item, change) as TextItem | CalloutItem;
      this.placeTextBox();
      this.redraw();
      this.events.onChange();
      return;
    }
    const changed = this.selection.map((item) => withStyle(item, change));
    if (changed.length > 0) this.commitChanged(changed, Object.keys(change).join());
    else this.events.onChange();
  }

  /** Saves new versions of the selected items. Quick changes of the same `kind` are one step to undo. */
  private commitChanged(changed: readonly Item[], kind: string): void {
    this.commit(replaceItems(this.doc, changed), `${this.selected.join()} ${kind}`);
  }

  selectAll(): void {
    if (!this.source || this.cropping || this.doc.items.length === 0) return;
    this.abandon();
    // With another tool, a press beside the items would draw instead of letting go of them.
    this.setTool("select");
    this.select(this.doc.items.map((i) => i.id));
    this.takeKeys();
  }

  /**
   * The keys that follow are meant for the picture, not for the button or capture clicked before:
   * there, Delete would put the whole capture in the Recycle Bin.
   */
  private takeKeys(): void {
    this.canvas.focus({ preventScroll: true });
  }

  /** Puts a picture on the image, ready to be moved. `file` is where it is kept. */
  addPicture(file: string, picture: ImageBitmap): void {
    if (!this.images) return;
    this.abandon();
    // Ends a text or a crop, and the next drag moves the picture instead of drawing on it.
    this.setTool("select");
    this.images.pictures.set(file, picture);
    const item = placePicture(file, { w: picture.width, h: picture.height }, this.doc, this.imageSize);
    this.selected = [item.id];
    this.commit({ ...this.doc, items: [...this.doc.items, item] });
    this.takeKeys();
  }

  deleteSelected(): void {
    if (this.selection.length === 0) return;
    const doc = removeItems(this.doc, this.selected);
    this.selected = [];
    this.commit(doc);
  }

  duplicateSelected(): void {
    if (this.selection.length === 0) return;
    const { doc, copies } = duplicateItems(this.doc, this.selected, 16 / Math.min(1, this.view.scale));
    this.selected = copies.map((i) => i.id);
    this.commit(doc);
  }

  restackSelected(to: "front" | "back"): void {
    if (this.selection.length > 0) this.commit(restack(this.doc, this.selected, to));
  }

  nudge(dx: number, dy: number): void {
    const moved = this.selection.map((item) => translate(item, dx, dy));
    if (moved.length > 0) this.commitChanged(moved, "nudge");
  }

  /** Esc: ends whatever is going on, one thing at a time. Returns whether there was something. */
  escape(): boolean {
    if (this.action) this.abandon();
    else if (this.cropping) this.endCrop(false);
    else if (this.selection.length > 0) this.select([]);
    else if (this.tool !== "select") this.setTool("select");
    else return false;
    return true;
  }

  private select(ids: readonly number[]): void {
    if (ids.join() === this.selected.join()) return;
    this.selected = ids;
    this.redraw();
    this.events.onChange();
  }

  private abandon(): void {
    if (!this.action) return;
    if (this.action.kind === "crop") this.cropping = this.action.start;
    if (this.action.kind === "select") this.selected = this.action.before;
    this.action = null;
    this.redraw();
    this.events.onChange();
  }

  /* ---------------------------------------------------------------- crop */

  endCrop(apply: boolean): void {
    if (!this.cropping) return;
    const crop = normalizeCrop(this.cropping, this.imageSize);
    this.cropping = null;
    this.action = null;
    this.tool = "select";
    this.canvas.style.cursor = "";
    const before = this.doc.crop;
    const changed = JSON.stringify(crop) !== JSON.stringify(before);
    if (apply && changed) this.commit({ ...this.doc, crop });
    this.view.show(visibleArea(this.doc, this.imageSize), true);
    this.redraw();
    this.events.onChange();
  }

  resetCrop(): void {
    if (!this.cropping) return;
    this.cropping = { x: 0, y: 0, ...this.imageSize };
    this.redraw();
    this.events.onChange();
  }

  /* ---------------------------------------------------------------- typing */

  private startTyping(item: TextItem | CalloutItem, isNew: boolean): void {
    this.typing = { item, isNew };
    this.selected = [item.id];
    this.textBoxEl.value = item.text;
    this.textBoxEl.hidden = false;
    this.placeTextBox();
    this.textBoxEl.focus({ preventScroll: true });
    if (!isNew) this.textBoxEl.select();
    this.redraw();
    this.events.onChange();
  }

  private onType(): void {
    if (!this.typing) return;
    this.typing.item = { ...this.typing.item, text: this.textBoxEl.value.replaceAll("\r", "") };
    this.placeTextBox();
    this.redraw();
  }

  /** Puts the text box exactly where the canvas draws the text. */
  private placeTextBox(): void {
    if (!this.typing) return;
    const { item } = this.typing;
    const box = textBox(item, measure);
    const pad = textPadding(item);
    const text = measure(item.text, item.size);
    const left = item.type === "text" ? box.x + pad.w : item.x - text.w / 2;
    const at = this.view.toView({ x: left, y: box.y + pad.h });
    const px = this.view.scale / devicePixelRatio;
    const el = this.textBoxEl.style;
    el.left = `${at.x / devicePixelRatio}px`;
    el.top = `${at.y / devicePixelRatio}px`;
    // Room for the caret after the last letter.
    el.width = `${text.w * px + item.size * px * 0.5 + 2}px`;
    el.height = `${text.h * px + 2}px`;
    el.fontSize = `${item.size * px}px`;
    el.lineHeight = String(LINE_HEIGHT);
    const onColor = item.type === "callout" || item.fill === "solid";
    el.color = onColor ? textOn(item.color) : item.color;
  }

  endTyping(): void {
    if (!this.typing) return;
    const { item, isNew } = this.typing;
    this.typing = null;
    this.textBoxEl.hidden = true;
    const before = this.doc.items.find((i) => i.id === item.id);
    if (isWorthKeeping(item)) {
      if (isNew) this.commit({ ...this.doc, items: [...this.doc.items, item] });
      else if (JSON.stringify(item) !== JSON.stringify(before)) this.commit(replaceItems(this.doc, [item]));
    } else {
      this.selected = [];
      if (!isNew) this.commit(removeItems(this.doc, [item.id]));
    }
    this.redraw();
    this.events.onChange();
  }

  /* ---------------------------------------------------------------- pointer */

  /** The pointer's place on the canvas, in canvas pixels. */
  private at(e: MouseEvent): Point {
    return { x: e.offsetX * devicePixelRatio, y: e.offsetY * devicePixelRatio };
  }

  /** CSS pixels as image pixels. */
  private slack(px: number): number {
    return (px * devicePixelRatio) / this.view.scale;
  }

  private handleAt(p: Point, handles: Handle[]): Handle | null {
    const reach = this.slack(REACH);
    return handles.findLast((h) => Math.abs(h.x - p.x) <= reach && Math.abs(h.y - p.y) <= reach) ?? null;
  }

  private onDown(e: PointerEvent): void {
    if (!this.source || this.action) return;
    if (this.typing) {
      // This click ends the text; it shouldn't also start the next one.
      e.preventDefault();
      this.endTyping();
      return;
    }
    const pan = e.button === 1 || (e.button === 0 && this.spaceDown);
    if (e.button !== 0 && !pan) return;
    // This also keeps the browser from moving the focus here.
    e.preventDefault();
    this.takeKeys();
    this.canvas.setPointerCapture(e.pointerId);
    if (pan) {
      this.action = { kind: "pan", from: this.at(e) };
      this.canvas.style.cursor = "grabbing";
      return;
    }
    const p = this.view.toImage(this.at(e));
    if (this.cropping) {
      const handle = this.handleAt(p, boxHandles(this.cropping))?.name;
      const c = this.cropping;
      const within = p.x > c.x && p.x < c.x + c.w && p.y > c.y && p.y < c.y + c.h;
      const whole = c.w === this.source.width && c.h === this.source.height;
      this.action = { kind: "crop", from: p, start: c, handle: handle ?? (within && !whole ? "move" : "new") };
      return;
    }

    // What is selected comes first, with any tool: what was just drawn can be put right.
    const { selection } = this;
    const handle = this.handleAt(p, this.selectionHandles);
    if (handle) {
      this.action = { kind: "handle", item: selection[0]!, handle: handle.name };
      return;
    }
    const held = itemAt(selection, p, this.slack(3), measure);
    if (held) {
      // With Shift, a click takes it off the selection.
      const clicked = e.shiftKey ? this.selected.filter((id) => id !== held.id) : [held.id];
      this.action = { kind: "move", from: p, items: selection, clicked, moved: false };
      return;
    }
    // Shift adds to what is selected.
    const before = e.shiftKey ? this.selected : [];
    if (this.tool === "select") {
      const item = itemAt(this.doc.items, p, this.slack(4), measure);
      const clicked = item ? [...before, item.id] : before;
      this.select(clicked);
      if (item) this.action = { kind: "move", from: p, items: this.selection, clicked, moved: false };
      else if (e.shiftKey || !this.view.overflows) this.action = { kind: "select", from: p, to: p, before };
      else {
        this.action = { kind: "pan", from: this.at(e) };
        this.canvas.style.cursor = "grabbing";
      }
      return;
    }
    if (this.tool === "crop") return;
    this.selected = [];
    const item = createItem(this.tool, nextId(this.doc.items), p, this.styles[this.tool], this.doc.items);
    this.action = { kind: "draw", from: p, item, before };
    this.redraw();
  }

  private onMove(e: PointerEvent): void {
    if (!this.source) return;
    const { action } = this;
    if (!action) {
      this.canvas.style.cursor = this.cursorAt(this.view.toImage(this.at(e)));
      return;
    }
    if (action.kind === "pan") {
      const at = this.at(e);
      this.view.pan(at.x - action.from.x, at.y - action.from.y);
      action.from = at;
      this.redraw();
      return;
    }
    // Every point the pen went through, not only one per frame.
    const events = action.kind === "draw" ? e.getCoalescedEvents?.() : undefined;
    for (const event of events?.length ? events : [e]) this.drag(action, this.view.toImage(this.at(event)), event);
    this.redraw();
  }

  private drag(action: Exclude<Action, { kind: "pan" }>, p: Point, e: PointerEvent): void {
    switch (action.kind) {
      case "draw":
        action.item = reshape(action.item, action.from, p, e.shiftKey);
        break;
      case "move": {
        const [dx, dy] = [p.x - action.from.x, p.y - action.from.y];
        // A click with a shaky hand moves nothing.
        if (!action.moved && Math.hypot(dx, dy) < this.slack(3)) return;
        action.moved = true;
        const ids = action.items.map((i) => i.id);
        action.items = this.doc.items.filter((i) => ids.includes(i.id)).map((i) => translate(i, dx, dy));
        break;
      }
      case "select":
        action.to = p;
        this.select([...action.before, ...this.framed(action).filter((id) => !action.before.includes(id))]);
        break;
      case "handle": {
        const original = this.doc.items.find((i) => i.id === action.item.id);
        if (original) action.item = dragHandle(original, action.handle, p, e.shiftKey, measure);
        break;
      }
      case "crop": {
        const { start, from, handle } = action;
        const image = this.imageSize;
        const q = { x: Math.min(image.w, Math.max(0, p.x)), y: Math.min(image.h, Math.max(0, p.y)) };
        if (handle === "move") {
          const x = Math.min(image.w - start.w, Math.max(0, start.x + p.x - from.x));
          const y = Math.min(image.h - start.h, Math.max(0, start.y + p.y - from.y));
          this.cropping = { ...start, x, y };
        } else if (handle === "new") {
          const drawn = resizeBox({ ...from, w: 0, h: 0 }, "se", q, e.shiftKey);
          if (drawn.w >= this.slack(4) && drawn.h >= this.slack(4)) this.cropping = drawn;
        } else {
          const sized = resizeBox(start, handle, q, e.shiftKey);
          if (sized.w >= 1 && sized.h >= 1) this.cropping = sized;
        }
        this.events.onChange();
        break;
      }
    }
  }

  /** The ids of what is in the frame that is dragged. */
  private framed({ from, to }: { from: Point; to: Point }): number[] {
    return itemsWithin(this.doc.items, boxBetween(from, to), measure).map((i) => i.id);
  }

  private onUp(e: PointerEvent): void {
    const { action } = this;
    if (!action) return;
    this.action = null;
    const p = this.view.toImage(this.at(e));
    switch (action.kind) {
      case "draw":
        this.finishDrawing(action.item, p, action.before);
        break;
      case "move":
        if (action.moved) this.commit(replaceItems(this.doc, action.items));
        // A click on one of several selects only that one.
        else this.select(action.clicked);
        break;
      case "handle":
        this.commit(replaceItems(this.doc, [action.item]));
        break;
      default:
        break;
    }
    this.canvas.style.cursor = this.cursorAt(p);
    this.redraw();
  }

  private finishDrawing(item: Item, p: Point, before: readonly number[]): void {
    if (item.type === "text") {
      this.startTyping(item, true);
    } else if (item.type === "callout") {
      // A click without a drag: the bubble goes above what was clicked.
      const near = Math.hypot(item.x - item.tx, item.y - item.ty) < this.slack(8);
      this.startTyping(near ? { ...item, x: item.tx + item.size * 2, y: item.ty - item.size * 2.4 } : item, true);
    } else if (isWorthKeeping(item)) {
      this.selected = [item.id];
      this.commit({ ...this.doc, items: [...this.doc.items, item] });
    } else {
      // A plain click selects, with any tool.
      const hit = itemAt(this.doc.items, p, this.slack(4), measure);
      this.selected = hit ? [...before, hit.id] : before;
      this.events.onChange();
    }
  }

  private onDoubleClick(e: MouseEvent): void {
    if (!this.source || this.typing || this.cropping) return;
    const item = itemAt(this.doc.items, this.view.toImage(this.at(e)), this.slack(4), measure);
    if (item?.type === "text" || item?.type === "callout") this.startTyping(item, false);
  }

  private onWheel(e: WheelEvent): void {
    e.preventDefault();
    if (!this.source) return;
    if (e.ctrlKey || e.metaKey) {
      this.zoomTo(this.view.scale * Math.exp(-Math.sign(e.deltaY) * Math.min(0.2, Math.abs(e.deltaY) / 500)), this.at(e));
      return;
    }
    if (!this.view.overflows) return;
    const lines = e.deltaMode === WheelEvent.DOM_DELTA_LINE ? 40 : 1;
    const [dx, dy] = e.shiftKey ? [e.deltaY, 0] : [e.deltaX, e.deltaY];
    this.view.pan(-dx * lines * devicePixelRatio, -dy * lines * devicePixelRatio);
    this.placeTextBox();
    this.redraw();
  }

  /** Space held down: the pointer moves the view. */
  setSpace(down: boolean): void {
    this.spaceDown = down;
    if (!this.action) this.canvas.style.cursor = down ? "grab" : this.cursorFor(this.tool);
  }

  private cursorFor(tool: ToolName): string {
    if (!this.source || tool === "select") return "";
    return tool === "text" ? "text" : "crosshair";
  }

  private cursorAt(p: Point): string {
    if (this.spaceDown) return "grab";
    if (this.cropping) {
      const handle = this.handleAt(p, boxHandles(this.cropping));
      return handle ? (CURSORS[handle.name] ?? "") : "crosshair";
    }
    const handle = this.handleAt(p, this.selectionHandles);
    if (handle) return CURSORS[handle.name] ?? "move";
    if (itemAt(this.selection, p, this.slack(3), measure)) return "move";
    if (this.tool === "select") {
      if (itemAt(this.doc.items, p, this.slack(4), measure)) return "move";
      return this.view.overflows ? "grab" : "";
    }
    return this.cursorFor(this.tool);
  }

  /* ---------------------------------------------------------------- zoom */

  zoomTo(scale: number, at?: Point): void {
    if (!this.source) return;
    this.view.zoomTo(scale, at);
    this.zoomed();
  }

  zoomBy(factor: number): void {
    this.zoomTo(this.view.scale * factor);
  }

  fit(): void {
    this.view.fit();
    this.zoomed();
  }

  private zoomed(): void {
    this.placeTextBox();
    this.redraw();
    this.events.onChange();
  }

  /* ---------------------------------------------------------------- drawing */

  /** Reads the colors of the canvas from the style sheet. */
  readTheme(): void {
    const style = getComputedStyle(document.documentElement);
    this.accent = style.getPropertyValue("--accent-line").trim() || this.accent;
    this.backdrop = style.getPropertyValue("--stage").trim() || this.backdrop;
    this.redraw();
  }

  showGrid(on: boolean): void {
    if (on === this.grid) return;
    this.grid = on;
    this.redraw();
  }

  private resize(): void {
    const w = Math.round(this.canvas.clientWidth * devicePixelRatio);
    const h = Math.round(this.canvas.clientHeight * devicePixelRatio);
    if (w === 0 || h === 0) return;
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    this.view.resize({ w, h });
    this.placeTextBox();
    this.draw();
    this.events.onChange();
  }

  redraw(): void {
    if (this.frameRequest) return;
    this.frameRequest = requestAnimationFrame(() => this.draw());
  }

  private draw(): void {
    cancelAnimationFrame(this.frameRequest);
    this.frameRequest = 0;
    const { ctx, view, images } = this;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.fillStyle = this.backdrop;
    ctx.fillRect(0, 0, this.canvas.width, this.canvas.height);
    if (!images) return;

    const { x, y, w, h } = view.frame;
    ctx.save();
    ctx.shadowColor = "rgba(0, 0, 0, 0.28)";
    ctx.shadowBlur = 18 * devicePixelRatio;
    ctx.shadowOffsetY = 3 * devicePixelRatio;
    ctx.fillStyle = PAPER;
    ctx.fillRect(x, y, w, h);
    ctx.restore();

    ctx.save();
    ctx.beginPath();
    ctx.rect(x, y, w, h);
    ctx.clip();
    const origin = view.toView({ x: 0, y: 0 });
    ctx.setTransform(view.scale, 0, 0, view.scale, origin.x, origin.y);
    // Enlarged, the pixels themselves are of interest.
    ctx.imageSmoothingEnabled = view.scale < 2;
    ctx.imageSmoothingQuality = "high";
    ctx.drawImage(images.image, 0, 0);
    drawItems(ctx, images, this.imageSize, this.live.items, {
      scale: view.scale,
      typing: this.typing?.item.id,
      backdrop: PAPER,
      blurs: this.blurs,
    });
    ctx.restore();

    // A crop has lines of its own.
    if (this.grid && !this.cropping) this.drawGrid();
    if (this.cropping) this.drawCrop(this.cropping);
    else if (!this.typing && this.action?.kind !== "draw") this.drawSelection();
    if (this.action?.kind === "select") this.drawFrame(boxBetween(this.action.from, this.action.to));
  }

  /**
   * Lines over the picture, to line things up by. Like the handles, they are only on the screen:
   * results are drawn by `render.ts`, which has none.
   */
  private drawGrid(): void {
    const { ctx, view } = this;
    const { x, y, w, h } = view.frame;
    const { xs, ys } = view.gridLines(GRID * devicePixelRatio);
    const width = Math.max(1, Math.round(devicePixelRatio));
    // A dark line and a light one beside it: one of them shows, whatever is below.
    for (const [offset, color] of [[0, "rgba(0, 0, 0, 0.16)"], [width, "rgba(255, 255, 255, 0.16)"]] as const) {
      ctx.beginPath();
      for (const at of xs) ctx.rect(at + offset, y, width, h);
      for (const at of ys) ctx.rect(x, at + offset, w, width);
      ctx.fillStyle = color;
      // All at once, or it would be stronger where they cross.
      ctx.fill();
    }
  }

  /** One item is changed by its handles; several are only moved together. */
  private get selectionHandles(): Handle[] {
    const [item, ...others] = this.selection;
    return item && others.length === 0 ? handlesOf(item, measure) : [];
  }

  private drawSelection(): void {
    const { ctx, selection } = this;
    for (const item of selection) {
      const line = item.type === "arrow" || item.type === "line";
      // The handles of a single line show well enough what is selected.
      if (line && selection.length === 1) continue;
      const r = this.rectToView(boundsOf(item, measure));
      const stroke = line || item.type === "pen" || item.type === "marker" ? (item.size / 2) * this.view.scale : 0;
      const gap = (item.type === "text" || stroke > 0 ? 4 * devicePixelRatio : 0) + stroke;
      ctx.lineWidth = devicePixelRatio;
      ctx.strokeStyle = "rgba(255, 255, 255, 0.9)";
      ctx.strokeRect(r.x - gap, r.y - gap, r.w + 2 * gap, r.h + 2 * gap);
      ctx.setLineDash([4 * devicePixelRatio, 3 * devicePixelRatio]);
      ctx.strokeStyle = this.accent;
      ctx.strokeRect(r.x - gap, r.y - gap, r.w + 2 * gap, r.h + 2 * gap);
      ctx.setLineDash([]);
    }
    for (const handle of this.selectionHandles) this.drawHandle(handle);
  }

  /** The frame that is dragged around what to select. */
  private drawFrame(frame: Rect): void {
    const { ctx } = this;
    const { x, y, w, h } = this.rectToView(frame);
    ctx.save();
    ctx.strokeStyle = this.accent;
    ctx.fillStyle = this.accent;
    ctx.lineWidth = devicePixelRatio;
    ctx.strokeRect(x, y, w, h);
    ctx.globalAlpha = 0.1;
    ctx.fillRect(x, y, w, h);
    ctx.restore();
  }

  private drawHandle(handle: Handle): void {
    const { ctx } = this;
    const p = this.view.toView(handle);
    ctx.beginPath();
    ctx.arc(p.x, p.y, HANDLE * devicePixelRatio, 0, Math.PI * 2);
    ctx.fillStyle = "#ffffff";
    ctx.fill();
    ctx.lineWidth = 1.6 * devicePixelRatio;
    ctx.strokeStyle = this.accent;
    ctx.stroke();
  }

  private drawCrop(crop: Rect): void {
    const { ctx } = this;
    const r = this.rectToView(crop);
    const all = this.view.frame;
    ctx.beginPath();
    ctx.rect(all.x, all.y, all.w, all.h);
    ctx.rect(r.x, r.y, r.w, r.h);
    ctx.fillStyle = "rgba(0, 0, 0, 0.55)";
    ctx.fill("evenodd");
    ctx.lineWidth = devicePixelRatio;
    ctx.strokeStyle = "rgba(255, 255, 255, 0.35)";
    ctx.beginPath();
    for (const third of [1 / 3, 2 / 3]) {
      ctx.moveTo(r.x + r.w * third, r.y);
      ctx.lineTo(r.x + r.w * third, r.y + r.h);
      ctx.moveTo(r.x, r.y + r.h * third);
      ctx.lineTo(r.x + r.w, r.y + r.h * third);
    }
    ctx.stroke();
    ctx.lineWidth = 2 * devicePixelRatio;
    ctx.strokeStyle = this.accent;
    ctx.strokeRect(r.x, r.y, r.w, r.h);
    for (const handle of boxHandles(crop)) this.drawHandle(handle);
  }

  private rectToView(r: Rect): Rect {
    const p = this.view.toView(r);
    return { x: p.x, y: p.y, w: r.w * this.view.scale, h: r.h * this.view.scale };
  }
}
