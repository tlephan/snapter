// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Editor, closeImages } from "./editor";
import { EMPTY_DOC, type Doc, type Item, type Point } from "./model";
import { VIEW, bitmap, openPage, pixels, type Page } from "./test-page";
import { DEFAULT_STYLES, type ToolName } from "./tools";
import { byId } from "./ui";

const IMAGE = { w: 400, h: 200 };
/** The image is shown at 100%, in the middle. */
const LEFT = (VIEW.w - IMAGE.w) / 2;
const TOP = (VIEW.h - IMAGE.h) / 2;

let page: Page;
let editor: Editor;
const makeEvents = () => ({ onEdit: vi.fn<() => void>(), onChange: vi.fn<() => void>(), onStyles: vi.fn<() => void>() });
let events: ReturnType<typeof makeEvents>;
let canvas: HTMLCanvasElement;
let box: HTMLTextAreaElement;

const images = () => ({ image: bitmap(IMAGE.w, IMAGE.h), pictures: new Map<string, ImageBitmap>() });
const open = (doc: Partial<Doc> = {}, size = IMAGE) => editor.open(pixels(size.w, size.h), images(), { ...EMPTY_DOC, ...doc });
const common = { color: "#112233", shadow: false, size: 10 };
const rect = (id: number, x: number, y: number, w = 40, h = 40): Item =>
  ({ ...common, id, type: "rect", x, y, w, h, fill: "solid", lineStyle: "solid" });
const text = (id: number, x: number, y: number, value = "Hello"): Item => ({ ...common, id, type: "text", x, y, text: value, fill: "none" });

/** A pointer event at a place on the image. */
function pointer(type: string, x: number, y: number, init: object = {}): PointerEvent {
  const e = new PointerEvent(type, { button: 0, pointerId: 1, cancelable: true, offsetX: x + LEFT, offsetY: y + TOP, ...init } as PointerEventInit);
  canvas.dispatchEvent(e);
  return e;
}
function drag(from: Point, to: Point, init: object = {}): void {
  pointer("pointerdown", from.x, from.y, init);
  pointer("pointermove", to.x, to.y, init);
  pointer("pointerup", to.x, to.y, init);
}
const click = (x: number, y: number, init: object = {}) => {
  pointer("pointerdown", x, y, init);
  pointer("pointerup", x, y, init);
};
function type(value: string): void {
  box.value = value;
  box.dispatchEvent(new Event("input"));
}
function wheel(init: object): void {
  const e = new WheelEvent("wheel", { cancelable: true });
  // happy-dom leaves out what a wheel event has in common with the other ones of a mouse.
  const all = { deltaX: 0, deltaY: 0, deltaMode: 0, offsetX: LEFT, offsetY: TOP, ctrlKey: false, shiftKey: false, ...init };
  for (const [name, value] of Object.entries(all)) Object.defineProperty(e, name, { value });
  canvas.dispatchEvent(e);
}
const ids = () => editor.doc.items.map((i) => i.id);
const selected = () => editor.selection.map((i) => i.id);
/** Clears what was drawn, and draws a frame. */
function drawn(): Page["canvas"] {
  page.canvas.calls.length = 0;
  editor.redraw();
  page.frame();
  return page.canvas;
}

beforeEach(() => {
  vi.useFakeTimers();
  page = openPage();
  canvas = byId<HTMLCanvasElement>("canvas");
  box = byId<HTMLTextAreaElement>("text-box");
  events = makeEvents();
  editor = new Editor(canvas, box, { ...DEFAULT_STYLES }, events);
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("without a capture", () => {
  it("does nothing", () => {
    expect(editor.isOpen).toBe(false);
    expect(editor.imageSize).toEqual({ w: 0, h: 0 });
    expect(editor.render()).toBeNull();
    drag({ x: 10, y: 10 }, { x: 90, y: 90 });
    canvas.dispatchEvent(new MouseEvent("dblclick"));
    wheel({ deltaY: 100, ctrlKey: true });
    editor.zoomTo(2);
    editor.selectAll();
    editor.addPicture("picture-1.png", bitmap(9, 9));
    editor.paste([rect(1, 0, 0)]);
    editor.setTool("crop");
    editor.resetCrop();
    editor.endCrop(true);
    editor.endTyping();
    type("nothing is being typed");
    expect(editor.zoom).toBe(1);
    expect(editor.cropSize).toBeNull();
    expect(events.onEdit).not.toHaveBeenCalled();
    expect(drawn().of("drawImage")).toHaveLength(0);
  });

  it("opens and closes one, and lets go of its images later", () => {
    const first = images();
    editor.open(pixels(IMAGE.w, IMAGE.h), first, EMPTY_DOC);
    expect(editor.isOpen).toBe(true);
    expect(editor.drawnOn).toBe(first);
    expect(drawn().of("drawImage")).toHaveLength(1);
    editor.setTool("crop");
    editor.close();
    expect([editor.isOpen, editor.tool, editor.cropSize]).toEqual([false, "select", null]);
    expect(first.image.close).not.toHaveBeenCalled();
    vi.advanceTimersByTime(5000);
    expect(first.image.close).toHaveBeenCalledOnce();
  });

  it("closes every picture with the image", () => {
    const all = { image: bitmap(1, 1), pictures: new Map([["picture-1.png", bitmap(1, 1)]]) };
    closeImages(all);
    expect(all.image.close).toHaveBeenCalledOnce();
    expect(all.pictures.get("picture-1.png")!.close).toHaveBeenCalledOnce();
  });
});

describe("drawing", () => {
  beforeEach(() => open());

  it("takes the keys from what was clicked before", () => {
    byId("btn-copy").focus();
    pointer("pointerdown", 10, 20);
    expect(document.activeElement).toBe(canvas);
    pointer("pointerup", 10, 20);
    byId("btn-copy").focus();
    editor.addPicture("picture-1.png", bitmap(9, 9));
    expect(document.activeElement, "Delete is for the picture").toBe(canvas);
  });

  it("keeps a step and a text at the pointer", () => {
    const slowly = () => {
      pointer("pointerdown", 50, 50);
      for (let i = 1; i <= 20; i++) pointer("pointermove", 50 + i, 50 + i);
      pointer("pointerup", 70, 70);
    };
    editor.setTool("step");
    slowly();
    expect(editor.doc.items).toMatchObject([{ type: "step", x: 70, y: 70 }]);
    editor.undo();
    editor.setTool("text");
    slowly();
    type("Hi");
    editor.endTyping();
    const { size } = editor.styles.text;
    expect(editor.doc.items).toMatchObject([{ type: "text", x: 70, y: 70 - size * 0.6, text: "Hi" }]);
  });

  it("adds what is dragged, selects it, and can undo it", () => {
    editor.setTool("rect");
    pointer("pointerdown", 10, 20);
    pointer("pointermove", 60, 90);
    expect(editor.doc.items, "not before the button is let go").toEqual([]);
    expect(drawn().of("roundRect")).toHaveLength(1);
    pointer("pointerup", 60, 90);
    expect(editor.doc.items).toMatchObject([{ id: 1, type: "rect", x: 10, y: 20, w: 50, h: 70 }]);
    expect(selected()).toEqual([1]);
    expect([editor.canUndo, editor.canRedo]).toEqual([true, false]);
    editor.undo();
    expect(ids()).toEqual([]);
    editor.undo();
    editor.redo();
    editor.redo();
    expect(ids()).toEqual([1]);
    expect(events.onEdit).toHaveBeenCalledTimes(3);
  });

  it("takes every point the pen went through", () => {
    editor.setTool("pen");
    pointer("pointerdown", 0, 0);
    const at = (x: number) => ({ offsetX: x + LEFT, offsetY: TOP, shiftKey: false });
    const move = (points: object[] | undefined, x: number) => {
      const e = new PointerEvent("pointermove", { offsetX: x + LEFT, offsetY: TOP } as PointerEventInit);
      Object.defineProperty(e, "getCoalescedEvents", { value: points && (() => points) });
      canvas.dispatchEvent(e);
    };
    move([at(10), at(20)], 20);
    move([], 30);
    move(undefined, 40);
    pointer("pointerup", 40, 0);
    expect(editor.doc.items).toMatchObject([{ points: [0, 0, 10, 0, 20, 0, 30, 0, 40, 0] }]);
  });

  it("selects with a click, whatever the tool, and never starts twice", () => {
    open({ items: [rect(1, 100, 100)] });
    editor.setTool("arrow");
    click(120, 120);
    expect(selected()).toEqual([1]);
    click(10, 10);
    expect(selected()).toEqual([]);
    expect(ids()).toEqual([1]);
    pointer("pointerdown", 10, 10);
    pointer("pointerdown", 30, 30);
    pointer("pointerup", 80, 80);
    expect(events.onEdit).not.toHaveBeenCalled();
  });

  it("ignores other buttons, and a drag that Windows breaks off", () => {
    editor.setTool("rect");
    drag({ x: 0, y: 0 }, { x: 50, y: 50 }, { button: 2 });
    pointer("pointerdown", 0, 0);
    pointer("pointermove", 50, 50);
    canvas.dispatchEvent(new PointerEvent("pointercancel"));
    canvas.dispatchEvent(new PointerEvent("pointercancel"));
    pointer("pointerup", 50, 50);
    expect(ids()).toEqual([]);
  });
});

describe("typing", () => {
  beforeEach(() => open());
  const key = (init: KeyboardEventInit) => {
    const e = new KeyboardEvent("keydown", { cancelable: true, bubbles: true, ...init });
    box.dispatchEvent(e);
    return e;
  };

  it("puts a text where the canvas was clicked", () => {
    editor.setTool("text");
    click(50, 60);
    expect(box.hidden).toBe(false);
    type("Hi\r\nthere");
    expect(editor.selection).toMatchObject([{ type: "text", text: "Hi\nthere" }]);
    expect(editor.doc.items).toEqual([]);
    // A click elsewhere only ends it.
    expect(pointer("pointerdown", 200, 100).defaultPrevented).toBe(true);
    expect(box.hidden).toBe(true);
    expect(editor.doc.items).toMatchObject([{ id: 1, text: "Hi\nthere" }]);
  });

  it("keeps no empty text", () => {
    editor.setTool("text");
    click(50, 60);
    type("  ");
    box.dispatchEvent(new Event("blur"));
    expect(ids()).toEqual([]);
    expect(events.onEdit).not.toHaveBeenCalled();
  });

  it("ends with Esc or Ctrl+Enter, not with other keys", () => {
    for (const [init, ends] of [[{ key: "Escape" }, true], [{ key: "Enter", ctrlKey: true }, true], [{ key: "Enter" }, false], [{ key: "a" }, false]] as const) {
      editor.setTool("select");
      editor.setTool("text");
      click(50, 60);
      expect(key(init).defaultPrevented, init.key).toBe(ends);
      expect(box.hidden, init.key).toBe(ends);
      editor.endTyping();
    }
  });

  it("changes a text after a double click, or removes an emptied one", () => {
    open({ items: [text(1, 50, 50), rect(2, 200, 100)] });
    const double = (x: number, y: number) => canvas.dispatchEvent(new MouseEvent("dblclick", { offsetX: x + LEFT, offsetY: y + TOP } as MouseEventInit));
    double(220, 120);
    double(390, 10);
    expect(box.hidden).toBe(true);
    double(60, 55);
    double(60, 55);
    expect(box.value).toBe("Hello");
    editor.endTyping();
    expect(events.onEdit, "nothing changed").not.toHaveBeenCalled();
    double(60, 55);
    type("Bye");
    editor.endTyping();
    expect(editor.doc.items[0]).toMatchObject({ id: 1, text: "Bye" });
    double(60, 55);
    type("");
    editor.endTyping();
    expect(ids()).toEqual([2]);
  });

  it("puts the bubble of a callout above a click, or where it was dragged", () => {
    editor.setTool("callout");
    click(100, 150);
    type("a");
    editor.endTyping();
    const { size } = DEFAULT_STYLES.callout;
    expect(editor.doc.items[0]).toMatchObject({ x: 100 + size * 2, y: 150 - size * 2.4, tx: 100, ty: 150 });
    editor.escape();
    drag({ x: 20, y: 20 }, { x: 300, y: 60 });
    type("b");
    editor.endTyping();
    expect(editor.doc.items[1]).toMatchObject({ x: 300, y: 60, tx: 20, ty: 20 });
  });

  it("takes a new color while typing, readable on a box", () => {
    editor.setTool("text");
    click(50, 60);
    type("a");
    editor.setStyle({ color: "#ffffff" });
    expect(box.style.color).toBe("#ffffff");
    editor.setStyle({ fill: "solid" });
    expect(box.style.color).toBe("#1a1a1a");
    expect(events.onEdit).not.toHaveBeenCalled();
    expect(editor.render()).not.toBeNull();
    expect(editor.doc.items).toMatchObject([{ color: "#ffffff", fill: "solid" }]);
    expect(editor.styles.text).toMatchObject({ color: "#ffffff", fill: "solid" });
  });
});

describe("the selection", () => {
  beforeEach(() => {
    open({ items: [rect(1, 20, 20), rect(2, 100, 20), rect(3, 300, 100)] });
    editor.setTool("select");
  });

  it("moves together, but not with a shaky hand", () => {
    editor.selectAll();
    expect(selected()).toEqual([1, 2, 3]);
    pointer("pointerdown", 40, 40);
    pointer("pointermove", 41, 41);
    pointer("pointerup", 41, 41);
    expect(selected(), "a click on one of several").toEqual([1]);
    expect(events.onEdit).not.toHaveBeenCalled();
    editor.selectAll();
    drag({ x: 40, y: 40 }, { x: 45, y: 50 });
    expect(editor.doc.items).toMatchObject([{ x: 25, y: 30 }, { x: 105, y: 30 }, { x: 305, y: 110 }]);
  });

  it("grows and shrinks with Shift and a click", () => {
    const shift = { shiftKey: true };
    click(40, 40, shift);
    click(120, 40, shift);
    expect(selected()).toEqual([1, 2]);
    click(200, 150, shift);
    expect(selected(), "beside them").toEqual([1, 2]);
    drag({ x: 320, y: 120 }, { x: 330, y: 125 }, shift);
    expect(selected(), "all of them are dragged").toEqual([1, 2, 3]);
    expect(editor.doc.items).toMatchObject([{ x: 30, y: 25 }, { x: 110, y: 25 }, { x: 310, y: 105 }]);
    click(130, 45, shift);
    expect(selected()).toEqual([1, 3]);
    click(130, 45);
    expect(selected()).toEqual([2]);
    expect(events.onEdit).toHaveBeenCalledOnce();
  });

  it("grows with Shift and a click with any tool, which still draws with a drag", () => {
    editor.setTool("rect");
    click(40, 40);
    click(120, 40, { shiftKey: true });
    expect(selected()).toEqual([1, 2]);
    click(200, 150, { shiftKey: true });
    expect(selected()).toEqual([1, 2]);
    drag({ x: 200, y: 100 }, { x: 230, y: 120 }, { shiftKey: true });
    expect(selected(), "a square").toEqual([4]);
    expect(editor.doc.items[3]).toMatchObject({ w: 30, h: 30 });
  });

  it("is what a frame is dragged around", () => {
    pointer("pointerdown", 10, 10);
    pointer("pointermove", 90, 90);
    expect(selected(), "while it is dragged").toEqual([1]);
    const frame = drawn().of("strokeRect").at(-1)!;
    expect(frame.args).toEqual([LEFT + 10, TOP + 10, 80, 80]);
    pointer("pointermove", 145, 90);
    pointer("pointerup", 145, 90);
    expect(selected()).toEqual([1, 2]);
    expect(drawn().of("strokeRect"), "the frame is gone").toHaveLength(4);

    drag({ x: 390, y: 190 }, { x: 290, y: 90 }, { shiftKey: true });
    expect(selected(), "Shift adds").toEqual([1, 2, 3]);
    drag({ x: 390, y: 190 }, { x: 290, y: 90 });
    expect(selected()).toEqual([3]);
    click(200, 150);
    expect(selected()).toEqual([]);
    expect(events.onEdit).not.toHaveBeenCalled();
  });

  it("is as before when the frame is given up", () => {
    click(40, 40);
    pointer("pointerdown", 390, 190, { shiftKey: true });
    pointer("pointermove", 290, 90, { shiftKey: true });
    expect(selected()).toEqual([1, 3]);
    expect(editor.escape()).toBe(true);
    pointer("pointerup", 290, 90);
    expect(selected()).toEqual([1]);
  });

  it("changes size by a handle", () => {
    click(40, 40);
    drag({ x: 60, y: 60 }, { x: 90, y: 80 });
    expect(editor.doc.items[0]).toMatchObject({ x: 20, y: 20, w: 70, h: 60 });
  });

  it("shows where it would be while it is dragged", () => {
    const first = () => drawn().of("roundRect")[0]!.args.slice(0, 4);
    click(40, 40);
    pointer("pointerdown", 40, 40);
    pointer("pointermove", 50, 40);
    expect(first()).toEqual([30, 20, 40, 40]);
    pointer("pointermove", 40, 40);
    pointer("pointerup", 40, 40);
    pointer("pointerdown", 60, 60);
    pointer("pointermove", 70, 70);
    expect(first()).toEqual([20, 20, 50, 50]);
    expect(editor.doc.items[0]).toMatchObject({ x: 20, w: 40 });
  });

  it("is deleted, copied, stacked and nudged", () => {
    editor.deleteSelected();
    editor.duplicateSelected();
    editor.restackSelected("front");
    editor.nudge(1, 1);
    expect(events.onEdit, "with nothing selected").not.toHaveBeenCalled();
    click(40, 40);
    editor.nudge(1, 0);
    editor.nudge(0, 2);
    expect(editor.doc.items[0]).toMatchObject({ x: 21, y: 22 });
    editor.undo();
    expect(editor.doc.items[0], "quick ones are one step").toMatchObject({ x: 20, y: 20 });
    editor.restackSelected("front");
    expect(ids()).toEqual([2, 3, 1]);
    editor.restackSelected("back");
    expect(ids()).toEqual([1, 2, 3]);
    editor.duplicateSelected();
    expect(selected()).toEqual([4]);
    expect(editor.doc.items[3]).toMatchObject({ x: 36, y: 36 });
    editor.deleteSelected();
    expect(ids()).toEqual([1, 2, 3]);
  });

  it("is pasted as it was when it was copied, each time beside the last one", () => {
    click(40, 40);
    const copied = editor.selection;
    editor.setStyle({ color: "#abcdef" });
    editor.deleteSelected();
    byId("btn-copy").focus();
    const first = editor.paste(copied);
    expect(document.activeElement, "Delete is for the copy").not.toBe(byId("btn-copy"));
    expect(editor.paste(first)).toMatchObject([{ id: 5 }]);
    expect(ids()).toEqual([2, 3, 4, 5]);
    expect(selected()).toEqual([5]);
    expect(editor.doc.items.slice(2)).toEqual([rect(4, 36, 36), rect(5, 52, 52)]);
    editor.undo();
    expect(ids(), "each is one step").toEqual([2, 3, 4]);
  });

  it("is pasted whatever is going on", () => {
    const items = [rect(1, 20, 20)];
    pointer("pointerdown", 40, 40);
    pointer("pointermove", 90, 90);
    editor.paste(items);
    pointer("pointerup", 90, 90);
    expect(editor.doc.items[0], "the drag ends").toMatchObject({ x: 20, y: 20 });
    expect(selected()).toEqual([4]);
    editor.setTool("rect");
    editor.paste(items);
    expect(editor.tool, "the next one can be drawn").toBe("rect");
    editor.setTool("crop");
    editor.paste(items);
    expect([editor.tool, editor.cropSize, editor.doc.crop]).toEqual(["select", null, null]);
    expect(selected()).toEqual([6]);
  });

  it("is not pasted when its picture isn't there any more", () => {
    editor.addPicture("picture-1.png", bitmap(10, 10));
    const copied = editor.selection;
    expect(editor.paste(copied)).toMatchObject([{ id: 5, file: "picture-1.png" }]);
    open();
    events.onEdit.mockClear();
    expect(editor.paste(copied)).toEqual([]);
    expect(events.onEdit).not.toHaveBeenCalled();
  });

  it("selects nothing where there is nothing", () => {
    byId("btn-copy").focus();
    editor.selectAll();
    expect(document.activeElement).not.toBe(byId("btn-copy"));
    open();
    editor.selectAll();
    expect(editor.tool).toBe("select");
    expect(selected()).toEqual([]);
  });

  it("is let go one thing at a time with Esc", () => {
    editor.setTool("rect");
    click(40, 40);
    pointer("pointerdown", 40, 40);
    expect(editor.escape(), "a drag").toBe(true);
    expect(selected()).toEqual([1]);
    expect(editor.escape(), "the selection").toBe(true);
    expect(selected()).toEqual([]);
    expect(editor.escape(), "the tool").toBe(true);
    expect(editor.tool).toBe("select");
    expect(editor.escape()).toBe(false);
    editor.setTool("crop");
    expect(editor.escape(), "a crop").toBe(true);
    expect(editor.cropSize).toBeNull();
  });

  it("shows a frame around it, but only the handles of a line", () => {
    expect(drawn().of("strokeRect")).toHaveLength(0);
    click(40, 40);
    expect(drawn().of("strokeRect")).toHaveLength(2);
    expect(page.canvas.of("arc")).toHaveLength(8);
    const line = { ...common, id: 1, type: "line", x1: 10, y1: 10, x2: 90, y2: 90, lineStyle: "solid" } as Item;
    const pen = { ...common, id: 2, type: "pen", points: [200, 10, 250, 60], lineStyle: "solid" } as Item;
    open({ items: [line, pen, text(3, 100, 100)] });
    click(50, 50);
    expect(drawn().of("strokeRect")).toHaveLength(0);
    expect(page.canvas.of("arc")).toHaveLength(2);
    editor.selectAll();
    expect(drawn().of("strokeRect"), "among others it has one").toHaveLength(6);
    expect(page.canvas.of("arc")).toHaveLength(0);
  });
});

describe("the style", () => {
  it("is for the tool, or for what is selected", () => {
    open({ items: [rect(1, 20, 20), text(2, 100, 100)] });
    editor.setTool("rect");
    expect(editor.subject).toMatchObject({ count: 0, types: ["rect"] });
    editor.setStyle({ size: 7 });
    expect(editor.styles.rect.size).toBe(7);
    expect(editor.doc.items[0]).toMatchObject({ size: 10 });
    click(40, 40);
    expect(editor.subject).toMatchObject({ count: 1, types: ["rect"], style: { size: 10 } });
    editor.setStyle({ size: 9 });
    expect(editor.doc.items[0]).toMatchObject({ size: 9 });
    expect(editor.styles.rect.size).toBe(9);
    editor.selectAll();
    events.onStyles.mockClear();
    editor.setStyle({ color: "#ff0000" });
    expect(editor.doc.items).toMatchObject([{ color: "#ff0000" }, { color: "#ff0000" }]);
    expect(events.onStyles, "a mix of types").not.toHaveBeenCalled();
  });

  it("is nobody's with the select or the crop tool", () => {
    open();
    for (const tool of ["select", "crop"] as const) {
      editor.setTool(tool);
      expect(editor.subject).toBeNull();
      editor.setStyle({ size: 9 });
    }
    expect(events.onStyles).not.toHaveBeenCalled();
  });

  it("of a picture is not for any tool", () => {
    open();
    editor.addPicture("picture-1.png", bitmap(100, 50));
    expect(editor.selection).toMatchObject([{ type: "picture", x: 150, y: 75, w: 100, h: 50 }]);
    editor.setStyle({ shadow: true });
    expect(editor.doc.items).toMatchObject([{ shadow: true }]);
    expect(events.onStyles).not.toHaveBeenCalled();
  });
});

describe("cropping", () => {
  beforeEach(() => {
    open();
    editor.setTool("crop");
  });

  it("takes the part that is dragged", () => {
    expect(editor.cropSize).toMatchObject({ w: 400, h: 200 });
    drag({ x: 50, y: 50 }, { x: 52, y: 52 });
    expect(editor.cropSize, "a click").toMatchObject({ w: 400, h: 200 });
    drag({ x: 50, y: 50 }, { x: 150, y: 110 });
    expect(editor.cropSize).toMatchObject({ w: 100, h: 60 });
    expect(drawn().calls.some((c) => c.name === "fill" && c.args[0] === "evenodd")).toBe(true);
    // By its middle it moves, up to the edge of the picture.
    drag({ x: 100, y: 80 }, { x: 999, y: 90 });
    expect(editor.cropSize).toMatchObject({ x: 300, y: 60, w: 100, h: 60 });
    drag({ x: 300, y: 60 }, { x: 200, y: 40 });
    drag({ x: 10, y: 10 }, { x: 10, y: 10 });
    editor.endCrop(true);
    expect(editor.doc.crop).toEqual({ x: 200, y: 40, w: 200, h: 80 });
    expect(editor.outputSize).toEqual({ w: 200, h: 80 });
    expect(editor.tool).toBe("select");
  });

  it("never gets smaller than a pixel by a handle", () => {
    drag({ x: 0, y: 0 }, { x: 400, y: 200 });
    expect(editor.cropSize).toMatchObject({ w: 400, h: 200 });
  });

  it("keeps showing the whole picture when something is undone meanwhile", () => {
    open({ crop: { x: 0, y: 0, w: 100, h: 100 } });
    editor.addPicture("picture-1.png", bitmap(10, 10));
    editor.setTool("crop");
    editor.undo();
    expect(ids()).toEqual([]);
    expect(drawn().of("rect")[0]!.args).toEqual([LEFT, TOP, IMAGE.w, IMAGE.h]);
  });

  it("goes back to how it was when given up", () => {
    drag({ x: 0, y: 0 }, { x: 50, y: 50 });
    expect(editor.cropSize).toMatchObject({ w: 350, h: 150 });
    pointer("pointerdown", 50, 50);
    pointer("pointermove", 90, 90);
    expect(editor.escape()).toBe(true);
    expect(editor.cropSize, "only the drag").toMatchObject({ w: 350, h: 150 });
    pointer("pointerup", 90, 90);
    editor.setTool("rect");
    expect([editor.cropSize, editor.doc.crop, editor.tool]).toEqual([null, null, "rect"]);
    expect(events.onEdit).not.toHaveBeenCalled();
  });

  it("can take the whole picture again", () => {
    open({ crop: { x: 10, y: 10, w: 50, h: 50 } });
    editor.setTool("crop");
    editor.setTool("crop");
    editor.endCrop(true);
    expect(events.onEdit, "nothing changed").not.toHaveBeenCalled();
    editor.setTool("crop");
    editor.resetCrop();
    editor.selectAll();
    editor.undo();
    editor.endCrop(true);
    expect(editor.doc.crop).toBeNull();
    editor.undo();
    expect(editor.doc.crop).toEqual({ x: 10, y: 10, w: 50, h: 50 });
  });
});

describe("the view", () => {
  const LARGE = { w: 4000, h: 3000 };
  const where = () => drawn().of("rect")[0]!.args.slice(0, 2) as [number, number];

  it("zooms with Ctrl and the wheel, and scrolls only a large picture", () => {
    open();
    wheel({ deltaY: 100 });
    expect(where()).toEqual([LEFT, TOP]);
    wheel({ deltaY: -100, ctrlKey: true });
    expect(editor.zoom).toBeGreaterThan(1);
    editor.fit();
    expect(editor.zoom).toBe(1);
    editor.zoomBy(2);
    expect(editor.zoom).toBe(2);

    open({}, LARGE);
    editor.zoomTo(1);
    const [x, y] = where();
    wheel({ deltaX: 10, deltaY: 20 });
    expect(where()).toEqual([x - 10, y - 20]);
    wheel({ deltaY: 20, shiftKey: true });
    expect(where()).toEqual([x - 30, y - 20]);
    wheel({ deltaY: 1, deltaMode: 1 });
    expect(where(), "a wheel that counts lines").toEqual([x - 30, y - 60]);
  });

  it("moves with Space, the middle button or the empty part", () => {
    open({}, LARGE);
    editor.zoomTo(1);
    const [x, y] = where();
    editor.setSpace(true);
    expect(canvas.style.cursor).toBe("grab");
    pointer("pointerdown", 0, 0);
    expect(canvas.style.cursor).toBe("grabbing");
    editor.setSpace(true);
    pointer("pointermove", 10, 5);
    pointer("pointerup", 10, 5);
    editor.setSpace(false);
    drag({ x: 0, y: 0 }, { x: 10, y: 5 }, { button: 1 });
    editor.setTool("select");
    drag({ x: 0, y: 0 }, { x: 10, y: 5 });
    expect(where()).toEqual([x + 30, y + 15]);
    drag({ x: 0, y: 0 }, { x: 10, y: 5 }, { shiftKey: true });
    expect(where(), "with Shift, it is a frame to select with").toEqual([x + 30, y + 15]);
    expect(ids()).toEqual([]);
  });

  it("follows the size of the window, unless it has none", () => {
    open();
    page.size.w = 0;
    page.resized();
    expect(canvas.width).toBe(VIEW.w);
    Object.assign(page.size, { w: 232, h: 800 });
    page.resized();
    expect(canvas.width).toBe(232);
    expect(editor.zoom).toBe(0.5);
    page.resized();
    expect(editor.zoom).toBe(0.5);
  });

  it("takes its colors from the style sheet, and draws again after the graphics card was reset", () => {
    open();
    expect(drawn().of("fillRect")[0]!.with.fillStyle).toBe("#e9e9e9");
    document.documentElement.style.setProperty("--stage", " #101010 ");
    document.documentElement.style.setProperty("--accent-line", "#00ff00");
    editor.readTheme();
    expect(drawn().of("fillRect")[0]!.with.fillStyle).toBe("#101010");
    page.canvas.calls.length = 0;
    canvas.dispatchEvent(new Event("contextrestored"));
    page.frame();
    expect(page.canvas.of("drawImage")).toHaveLength(1);
  });

  it("says with the pointer what a press would do", () => {
    const cursor = (x: number, y: number) => {
      pointer("pointermove", x, y);
      return canvas.style.cursor;
    };
    const callout = { ...common, id: 2, type: "callout", x: 300, y: 50, tx: 200, ty: 150, text: "Hello" } as Item;
    open({ items: [rect(1, 20, 20), callout] });
    editor.setTool("text");
    expect(cursor(150, 150)).toBe("text");
    editor.setTool("rect");
    expect(cursor(40, 40)).toBe("crosshair");
    click(40, 40);
    expect(cursor(40, 40)).toBe("move");
    expect(cursor(60, 60)).toBe("nwse-resize");
    editor.setTool("select");
    expect([cursor(40, 40), cursor(150, 180)]).toEqual(["move", ""]);
    pointer("pointerdown", 150, 180);
    expect(canvas.style.cursor, "all of it can be seen").toBe("");
    pointer("pointerup", 150, 180);
    click(300, 50);
    expect(cursor(200, 150), "the tip of a callout").toBe("move");
    editor.setSpace(true);
    expect(cursor(40, 40)).toBe("grab");
    editor.setSpace(false);
    editor.setTool("crop");
    expect([cursor(0, 100), cursor(100, 100)]).toEqual(["ew-resize", "crosshair"]);
    open({}, LARGE);
    editor.zoomTo(1);
    expect(cursor(0, 0)).toBe("grab");
  });

  it("asks for one frame at a time", () => {
    open();
    const ask = vi.fn(() => 1);
    vi.stubGlobal("requestAnimationFrame", ask);
    editor.redraw();
    editor.redraw();
    expect(ask).toHaveBeenCalledOnce();
  });
});

it("tells which tool is on", () => {
  open();
  for (const tool of ["select", "arrow", "text"] satisfies ToolName[]) {
    editor.setTool(tool);
    events.onChange.mockClear();
    editor.setTool(tool);
    expect(events.onChange, "the same again").not.toHaveBeenCalled();
    expect(editor.tool).toBe(tool);
  }
});
