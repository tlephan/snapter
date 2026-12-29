import { describe, expect, it } from "vitest";
import {
  DASHES,
  EMPTY_DOC,
  SIZE_RANGE,
  addCopies,
  blurArea,
  boundsOf,
  createItem,
  dashesAlong,
  dashesOf,
  dragHandle,
  handlesOf,
  hasLineStyle,
  isComplete,
  isOn,
  isWorthKeeping,
  itemAt,
  itemsWithin,
  nextId,
  normalizeCrop,
  outlineDashes,
  parseDoc,
  pictureFiles,
  placePicture,
  removeItems,
  replaceItems,
  reshape,
  resizeBox,
  restack,
  sharedStyle,
  snapAngle,
  textBox,
  translate,
  withStyle,
  type BlurItem,
  type BoxItem,
  type Doc,
  type DrawnType,
  type Item,
  type LineStyle,
  type Measure,
  type Style,
  type TextItem,
} from "./model";

const style: Style = { color: "#112233", shadow: true, size: 10, fill: "none", lineStyle: "solid" };
/** Ten wide per letter, one `size` high per line. */
const measure: Measure = (text, size) => {
  const lines = text.split("\n");
  return { w: Math.max(...lines.map((l) => l.length)) * 10, h: lines.length * size };
};
const make = (type: DrawnType, x: number, y: number, x2: number, y2: number, change: Partial<Style> = {}): Item =>
  reshape(createItem(type, 1, { x, y }, { ...style, ...change }, []), { x, y }, { x: x2, y: y2 }, false);
const on = (item: Item, x: number, y: number, slack = 0) => isOn(item, { x, y }, slack, measure);
const TYPES = Object.keys(SIZE_RANGE) as DrawnType[];
const LINES: readonly DrawnType[] = ["arrow", "line", "rect", "ellipse", "pen", "marker"];
const DASHED = (Object.keys(DASHES) as LineStyle[]).filter((name) => name !== "solid");
const sum = (values: readonly number[]) => values.reduce((a, b) => a + b, 0);

describe("drawing", () => {
  it("shapes boxes in any direction", () => {
    expect(make("rect", 50, 60, 20, 10)).toMatchObject({ x: 20, y: 10, w: 30, h: 50, fill: "none" });
    const start = { x: 50, y: 50 };
    const square = reshape(createItem("ellipse", 1, start, style, []), start, { x: 20, y: 60 }, true);
    expect(square).toMatchObject({ x: 20, y: 50, w: 30, h: 30 });
  });

  it("keeps lines straight with Shift", () => {
    const p = snapAngle({ x: 0, y: 0 }, { x: 100, y: 8 });
    expect(p.y).toBeCloseTo(0);
    expect(p.x).toBeCloseTo(Math.hypot(100, 8));
    const diagonal = snapAngle({ x: 10, y: 10 }, { x: 20, y: 21 });
    expect(diagonal.x - 10).toBeCloseTo(diagonal.y - 10);
  });

  it("collects pen points, but not ones on the same spot", () => {
    let pen = createItem("pen", 1, { x: 0, y: 0 }, style, []);
    for (const x of [0.5, 5, 5.5, 10]) pen = reshape(pen, { x: 0, y: 0 }, { x, y: 0 }, false);
    expect(pen).toMatchObject({ points: [0, 0, 5, 0, 10, 0] });
    const straight = reshape(pen, { x: 0, y: 0 }, { x: 50, y: 1 }, true);
    expect(straight).toMatchObject({ points: [0, 0, expect.any(Number), expect.any(Number)] });
  });

  it("keeps a step and a text at the pointer, however many moves it takes", () => {
    const start = { x: 50, y: 50 };
    for (const type of ["step", "text"] as const) {
      const first = createItem(type, 1, start, style, []) as Extract<Item, { x: number }>;
      let item: Item = first;
      for (let i = 1; i <= 20; i++) item = reshape(item, start, { x: 50 + i, y: 50 - i }, false);
      expect(item, type).toEqual({ ...first, x: first.x + 20, y: first.y - 20 });
    }
  });

  it("numbers steps after the highest one", () => {
    const at = { x: 0, y: 0 };
    const one = createItem("step", 1, at, style, []);
    const two = createItem("step", 2, at, style, [one]);
    expect([one, two]).toMatchObject([{ n: 1 }, { n: 2 }]);
    expect(createItem("step", 3, at, style, [two])).toMatchObject({ n: 3 });
    expect(nextId([one, two])).toBe(3);
  });

  it("drops what a click leaves behind", () => {
    for (const type of ["arrow", "line", "rect", "ellipse", "blur", "pen", "marker"] as const) {
      expect(isWorthKeeping(make(type, 5, 5, 5, 5)), type).toBe(false);
      expect(isWorthKeeping(make(type, 5, 5, 50, 50)), type).toBe(true);
    }
    expect(isWorthKeeping({ ...make("text", 5, 5, 5, 5), text: " \n" } as Item)).toBe(false);
  });
});

describe("hitting", () => {
  it("catches an empty shape only on its outline", () => {
    for (const type of ["rect", "ellipse"] as const) {
      const empty = make(type, 0, 0, 100, 100);
      expect(on(empty, 0, 50), type).toBe(true);
      expect(on(empty, -9, 50), type).toBe(false);
      expect(on(empty, -9, 50, 5), type).toBe(true);
      expect(on(empty, 50, 50), type).toBe(false);
      expect(on(make(type, 0, 0, 100, 100, { fill: "tint" }), 50, 50), type).toBe(true);
    }
    expect(on(make("ellipse", 0, 0, 100, 100, { fill: "solid" }), 5, 5), "corner").toBe(false);
    // Thinner than its own line.
    expect(on(make("ellipse", 0, 0, 100, 4), 50, 2)).toBe(true);
  });

  it("catches lines along their length", () => {
    const line = make("line", 0, 0, 100, 100);
    expect(on(line, 50, 52)).toBe(true);
    expect(on(line, 90, 10)).toBe(false);
    expect(on(line, 120, 120)).toBe(false);
    const pen = { ...make("pen", 0, 0, 100, 0), points: [0, 0, 100, 0, 100, 100] } as Item;
    expect(on(pen, 100, 60)).toBe(true);
    expect(on(pen, 50, 50)).toBe(false);
  });

  it("catches a callout by its bubble and its tail", () => {
    const callout = { ...make("callout", 0, 0, 200, 0), text: "Hello" } as Item;
    expect(on(callout, 200, 0)).toBe(true);
    expect(on(callout, 60, 1)).toBe(true);
    expect(on(callout, 60, 30)).toBe(false);
  });

  it("finds the topmost item, and blurs last", () => {
    const solid = (id: number, type: DrawnType) => ({ ...make(type, 0, 0, 100, 100, { fill: "solid" }), id }) as Item;
    const items = [solid(1, "rect"), solid(2, "rect"), solid(3, "blur")];
    const at = (list: Item[], x: number) => itemAt(list, { x, y: 50 }, 0, measure)?.id;
    expect(at(items, 50)).toBe(2);
    expect(at([items[2]!], 50)).toBe(3);
    expect(at(items, 500)).toBeUndefined();
  });
});

describe("changing", () => {
  it("moves every type without changing its size", () => {
    for (const type of TYPES) {
      const item = { ...make(type, 10, 20, 60, 90), text: "ab" } as Item;
      const before = boundsOf(item, measure);
      const after = boundsOf(translate(item, 5, -7), measure);
      expect(after, type).toEqual({ ...before, x: before.x + 5, y: before.y - 7 });
    }
  });

  it("resizes from every side, also inside out", () => {
    const r = { x: 10, y: 10, w: 100, h: 50 };
    expect(resizeBox(r, "se", { x: 60, y: 30 })).toEqual({ x: 10, y: 10, w: 50, h: 20 });
    expect(resizeBox(r, "n", { x: 999, y: 0 })).toEqual({ x: 10, y: 0, w: 100, h: 60 });
    expect(resizeBox(r, "w", { x: 130, y: 0 })).toEqual({ x: 110, y: 10, w: 20, h: 50 });
    expect(resizeBox(r, "nw", { x: 80, y: 50 }, true)).toEqual({ x: 80, y: 30, w: 30, h: 30 });
  });

  it("puts a handle where it was dragged", () => {
    for (const type of TYPES) {
      const item = { ...make(type, 100, 100, 200, 160, { size: 30 }), text: "ab" } as Item;
      for (const handle of handlesOf(item, measure)) {
        const same = dragHandle(item, handle.name, handle, false, measure);
        expect(boundsOf(same, measure), `${type} ${handle.name}`).toEqual(boundsOf(item, measure));
      }
    }
    const arrow = dragHandle(make("arrow", 0, 0, 10, 10), "start", { x: 5, y: 6 }, false, measure);
    expect(arrow).toMatchObject({ x1: 5, y1: 6, x2: 10, y2: 10 });
  });

  it("scales text within its limits", () => {
    const text = { ...make("text", 0, 0, 0, 0, { size: 20 }), text: "ab" } as Item;
    const { x, y } = handlesOf(text, measure)[0]!;
    expect(dragHandle(text, "scale", { x, y: y + 20 }, false, measure).size).toBe(40);
    expect(dragHandle(text, "scale", { x, y: y + 9999 }, false, measure).size).toBe(SIZE_RANGE.text[1]);
    expect(dragHandle(text, "scale", { x, y: y - 9999 }, false, measure).size).toBe(SIZE_RANGE.text[0]);
  });

  it("gives a fill only to what has one", () => {
    expect(withStyle(make("rect", 0, 0, 9, 9), { fill: "solid", size: 3 })).toMatchObject({ fill: "solid", size: 3 });
    expect(withStyle(make("arrow", 0, 0, 9, 9), { fill: "solid", color: "#000000" })).not.toHaveProperty("fill");
  });

  it("gives a line style only to what draws a line", () => {
    const change = { lineStyle: "dash", size: 20 } as const;
    for (const type of TYPES) {
      const [made, changed] = [make(type, 0, 0, 9, 9, { lineStyle: "dot" }), withStyle(make(type, 0, 0, 9, 9), change)];
      expect(hasLineStyle(type), type).toBe(LINES.includes(type));
      if (LINES.includes(type)) {
        expect(made, type).toMatchObject({ lineStyle: "dot" });
        expect(changed, type).toMatchObject(change);
      } else {
        expect(made, type).not.toHaveProperty("lineStyle");
        expect(changed, type).not.toHaveProperty("lineStyle");
      }
    }
  });

  it("follows every dash with a gap", () => {
    // Canvas repeats an odd list once more, with dashes and gaps swapped.
    for (const [name, dashes] of Object.entries(DASHES)) expect(dashes.length % 2, name).toBe(0);
  });

  it("ends a line with a whole dash, close to its usual length", () => {
    expect(dashesAlong("solid", 5, 100)).toEqual([]);
    // 2 and 1 line widths: five dashes and the four gaps between them are 14 widths long.
    expect(dashesAlong("dash", 5, 70)).toEqual([10, 5, 10, 5, 10, 5, 10, 5, 10, 5]);
    for (const name of DASHED) {
      for (const length of [200, 233, 1000.5]) {
        const dashes = dashesAlong(name, 5, length);
        expect(sum(dashes) - dashes.at(-1)!, name).toBeCloseTo(length);
        expect(dashes[0]! / dashesOf(name, 5)[0]!, `${name} ${length}`).toBeCloseTo(1, 0);
      }
    }
  });

  it("draws dashes of a thin or a very short line that can be seen", () => {
    expect(dashesOf("dot", 1)).toEqual([2, 2]);
    expect(dashesAlong("dash", 20, 12)).toEqual([12, 6]);
    for (const name of DASHED) expect(dashesAlong(name, 20, 0).every((d) => d === 0), name).toBe(true);
  });

  it("puts a dash on every corner of a box", () => {
    const radius = 4;
    const corner = (Math.PI / 2) * radius;
    const boxes = [[400, 300], [121, 64], [90, 17], [12, 40], [9, 9]] as const;
    for (const name of DASHED) {
      for (const [w, h] of boxes) {
        const { dashes, offset } = outlineDashes(make("rect", 10, 10, 10 + w, 10 + h, { lineStyle: name, size: 5 }) as BoxItem, radius);
        const [across, down] = [w - 2 * radius, h - 2 * radius];
        // Once around, without a rest where the end meets the start.
        expect(sum(dashes), name).toBeCloseTo(2 * (across + down) + 4 * corner);
        // The outline starts where the first corner ends.
        const corners = [0, across + corner, across + down + 2 * corner, 2 * across + down + 3 * corner];
        for (const end of corners) {
          let to = -offset;
          const at = dashes.findIndex((d) => (to += d) > end - corner / 2);
          expect(at % 2, `${name}, ${w} × ${h}`).toBe(0);
          // Near the middle of that dash, unless the box is tiny.
          if (h > 50) expect(Math.abs(to - dashes[at]! / 2 - (end - corner / 2)), `${name}, ${w} × ${h}`).toBeLessThan(dashes[at]! / 8);
        }
      }
    }
    expect(outlineDashes(make("rect", 0, 0, 50, 50) as BoxItem, radius)).toEqual({ dashes: [], offset: 0 });
  });

  it("goes around an ellipse without a rest", () => {
    const around = (w: number, h: number) => sum(outlineDashes(make("ellipse", 0, 0, w, h, { lineStyle: "dash-dot-dot", size: 5 }) as BoxItem, 0).dashes);
    expect(around(100, 100)).toBeCloseTo(Math.PI * 100);
    // Nearly flat: there and back.
    expect(Math.abs(around(1000, 0.001) - 2000)).toBeLessThan(1);
    expect(around(0, 0)).toBe(0);
  });

  it("edits documents without touching the old one", () => {
    const items = [1, 2, 3].map((id) => ({ ...make("rect", 0, 0, 9, 9), id }) as Item);
    const doc: Doc = { ...EMPTY_DOC, items };
    const ids = (d: Doc) => d.items.map((i) => i.id);
    expect(ids(restack(doc, [1], "front"))).toEqual([2, 3, 1]);
    expect(ids(restack(doc, [3], "back"))).toEqual([3, 1, 2]);
    expect(ids(removeItems(doc, [2]))).toEqual([1, 3]);
    expect(replaceItems(doc, [translate(items[1]!, 1, 1)]).items[1]).toMatchObject({ x: 1, y: 1 });
    expect(ids(doc)).toEqual([1, 2, 3]);
  });
});

describe("steps", () => {
  const step = (id: number, n: number): Item => ({ ...createItem("step", id, { x: 0, y: 0 }, style, []), n }) as Item;
  const doc: Doc = { ...EMPTY_DOC, items: [step(1, 1), step(2, 2), { ...make("rect", 0, 0, 9, 9), id: 3 } as Item, step(4, 3), step(5, 4)] };
  const left = (...ids: number[]) => removeItems(doc, ids).items.flatMap((i) => (i.type === "step" ? [i.n] : []));

  it("move up when one before them is removed", () => {
    expect(left(1)).toEqual([1, 2, 3]);
    expect(left(2)).toEqual([1, 2, 3]);
    expect(left(5)).toEqual([1, 2, 3]);
    expect(left(1, 4)).toEqual([1, 2]);
    expect(left(1, 2, 4, 5)).toEqual([]);
    expect(doc.items, "undo still has them").toMatchObject([{ n: 1 }, { n: 2 }, { id: 3 }, { n: 3 }, { n: 4 }]);
  });

  it("stay when no number is missing, and a gap from before does, too", () => {
    expect(left(3)).toEqual([1, 2, 3, 4]);
    const twice = { ...doc, items: [...doc.items, step(6, 2)] };
    expect(removeItems(twice, [2]).items.map((i) => ("n" in i ? i.n : null))).toEqual([1, null, 3, 4, 2]);
    const gap = { ...EMPTY_DOC, items: [step(1, 2), step(2, 5), step(3, 7)] };
    expect(removeItems(gap, [2]).items).toMatchObject([{ n: 2 }, { n: 6 }]);
  });
});

describe("several at once", () => {
  const items = (["rect", "arrow", "marker", "blur"] as const).map(
    (type, i) => ({ ...make(type, 10 * i, 0, 10 * i + 9, 9, { shadow: i < 2 }), id: i + 1 }) as Item,
  );
  const doc: Doc = { ...EMPTY_DOC, items };
  const ids = (d: Doc) => d.items.map((i) => i.id);

  it("keep their order when stacked", () => {
    expect(ids(restack(doc, [3, 1], "front"))).toEqual([2, 4, 1, 3]);
    expect(ids(restack(doc, [4, 2], "back"))).toEqual([2, 4, 1, 3]);
    expect(ids(restack(doc, [1, 2, 3, 4], "front"))).toEqual([1, 2, 3, 4]);
  });

  it("are changed, copied and removed together", () => {
    const moved = replaceItems(doc, items.slice(0, 2).map((i) => translate(i, 5, 5)));
    expect(moved.items).toMatchObject([{ x: 5, y: 5 }, { x1: 15, y1: 5 }, { id: 3 }, { id: 4 }]);
    expect(moved.items[3]).toBe(items[3]);
    const { doc: twice, copies } = addCopies(doc, [items[0]!, items[3]!], 7);
    expect(ids(twice)).toEqual([1, 2, 3, 4, 5, 6]);
    expect(copies).toMatchObject([{ id: 5, type: "rect", x: 7, y: 7 }, { id: 6, type: "blur", x: 37, y: 7 }]);
    expect(ids(removeItems(twice, [1, 2, 3, 4]))).toEqual([5, 6]);
    expect(addCopies(EMPTY_DOC, items.slice(1, 2), 7).doc.items, "also when it is gone").toEqual([{ ...translate(items[1]!, 7, 7), id: 1 }]);
  });

  it("take only what their type has", () => {
    const change = { color: "#00ff00", shadow: true, fill: "solid" } as const;
    const [rect, arrow, marker, blur] = items.map((i) => withStyle(i, change));
    expect(rect).toMatchObject({ color: "#00ff00", shadow: true, fill: "solid", size: 10 });
    expect(arrow).toMatchObject({ color: "#00ff00", shadow: true });
    expect(arrow).not.toHaveProperty("fill");
    expect(marker).toMatchObject({ color: "#00ff00", shadow: false });
    expect(blur).toEqual({ ...items[3], fill: "solid" });
  });

  it("are taken by a frame around all of each", () => {
    const within = (x: number, y: number, w: number, h: number) => itemsWithin(items, { x, y, w, h }, measure).map((i) => i.id);
    expect(within(0, 0, 39, 9)).toEqual([1, 2, 3, 4]);
    expect(within(-5, -5, 26, 20), "the third one is only touched").toEqual([1, 2]);
    expect(within(2, 2, 5, 5), "inside the first one").toEqual([]);
  });

  it("show what they have in common", () => {
    const [rect, arrow, marker, blur] = items as [Item, Item, Item, Item];
    expect(sharedStyle([rect])).toEqual({ types: ["rect"], style: { ...style, size: 10 } });
    const all = sharedStyle([blur, rect, arrow, marker, rect]);
    expect(all.types).toEqual(["blur", "rect", "arrow", "marker"]);
    // A blur's color and a highlighter's missing shadow say nothing.
    expect(all.style).toMatchObject({ color: "#112233", shadow: true });
    expect(sharedStyle([{ ...blur, color: "#000000" }, rect]).style.color).toBe("#112233");
    expect(sharedStyle([rect, { ...arrow, color: "#000000" }]).style.color).toBe("");
    expect(sharedStyle([rect, { ...arrow, shadow: false }]).style.shadow).toBe(false);
  });
});

describe("saved edits", () => {
  const image = { w: 300, h: 200 };

  it("come back as they were", () => {
    const items = TYPES.map((type, i) => {
      const item = { ...make(type, 10, 10, 90, 80, { size: 30 }), id: i + 1 } as Item;
      return "text" in item ? { ...item, text: "ab" } : item;
    });
    const doc: Doc = { version: 1, crop: { x: 5, y: 6, w: 100, h: 90 }, items };
    expect(parseDoc(JSON.stringify(doc), image)).toEqual(doc);
  });

  it("survive damage", () => {
    expect(parseDoc(null, image)).toBe(EMPTY_DOC);
    for (const bad of ["", "null", "[]", "{", '{"items":5}']) {
      expect(parseDoc(bad, image), bad).toEqual(EMPTY_DOC);
    }
    const good = make("rect", 1, 1, 50, 50);
    const items = [
      { ...good, id: 7, size: 5000, extra: undefined },
      { ...good, id: 7 }, // the same id again
      { ...good, id: 8, x: null },
      { ...good, id: 9, color: "url(x)" },
      { ...good, id: 10, type: "constructor" },
      { ...good, id: 11, type: "pen", points: [1, 2, 3] },
      { ...good, id: 12, type: "text" },
      { ...good, id: 13, type: ["rect"] },
      { ...good, id: 14, w: 1e9 }, // its dashes would take all the memory
      { ...good, id: 15, type: "pen", points: [1, 2, 3, -1e300] },
      "rect",
    ];
    const doc = parseDoc(JSON.stringify({ items, crop: { x: "0" } }), image);
    expect(doc.items.map((i) => i.id)).toEqual([7]);
    expect(doc.items[0]!.size).toBe(SIZE_RANGE.rect[1]);
    expect(doc.crop).toBeNull();
  });

  it("leave out a fill or a line style of a type that has none", () => {
    const text = { ...make("text", 1, 1, 50, 50), text: "ab" };
    const parse = (item: object) => parseDoc(JSON.stringify({ items: [item] }), image).items;
    expect(parse({ ...text, lineStyle: "x", fill: 5 })).toEqual([text]);
    expect(parse({ ...make("line", 1, 1, 50, 50), fill: "x" })).toEqual([make("line", 1, 1, 50, 50)]);
  });

  it("say when something is missing, which may be what hid a secret", () => {
    const complete = (json: string | null) => isComplete(json, parseDoc(json, image));
    const blur = { ...make("blur", 10, 10, 90, 80), id: 1 };
    const crop = { x: 5, y: 6, w: 100, h: 90 };
    expect(complete(null)).toBe(true);
    expect(complete(JSON.stringify(EMPTY_DOC))).toBe(true);
    expect(complete(JSON.stringify({ version: 1, crop, items: [blur] }))).toBe(true);
    for (const bad of ["", "null", "[]", "{", '{"items":5}']) expect(complete(bad), bad).toBe(false);
    const other = { ...blur, id: 2 };
    for (const items of [[blur, { ...other, x: null }], [blur, { ...other, type: "pixelate" }], [blur, blur]]) {
      expect(complete(JSON.stringify({ version: 1, crop: null, items }))).toBe(false);
    }
    expect(complete(JSON.stringify({ version: 1, crop: { ...crop, w: "100" }, items: [blur] }))).toBe(false);
  });

  it("keep the style of a line, and open without one", () => {
    for (const type of LINES) {
      const item = make(type, 1, 1, 50, 50, { lineStyle: "dash-dot-dot" });
      const parse = (lineStyle: unknown) => parseDoc(JSON.stringify({ items: [{ ...item, lineStyle }] }), image).items;
      expect(parse("dash-dot-dot"), type).toEqual([item]);
      // From an older version, damaged, or from a later one.
      for (const other of [undefined, null, 5, "wavy", "constructor"]) {
        expect(parse(other), `${type} ${String(other)}`).toEqual([{ ...item, lineStyle: "solid" }]);
      }
    }
  });

  it("crop to whole pixels inside the image", () => {
    expect(normalizeCrop({ x: 10.4, y: -5, w: 50.2, h: 100 }, image)).toEqual({ x: 10, y: 0, w: 51, h: 95 });
    expect(normalizeCrop({ x: 0, y: 0, w: 300, h: 200 }, image)).toBeNull();
    expect(normalizeCrop({ x: -10, y: -10, w: 900, h: 900 }, image)).toBeNull();
    expect(normalizeCrop({ x: 400, y: 10, w: 50, h: 50 }, image)).toBeNull();
  });
});

describe("pictures on a canvas", () => {
  const canvas = { w: 1000, h: 500 };
  const put = (w: number, h: number, doc: Doc = EMPTY_DOC, file = "picture-1.png") => placePicture(file, { w, h }, doc, canvas);
  const picture = put(200, 100);

  it("start in the middle of what is visible, no larger than that", () => {
    expect(picture).toMatchObject({ type: "picture", x: 400, y: 200, w: 200, h: 100, id: 1 });
    expect(put(4000, 1000)).toMatchObject({ x: 0, y: 125, w: 1000, h: 250 });
    expect(put(100, 100, { ...EMPTY_DOC, crop: { x: 0, y: 0, w: 200, h: 50 } })).toMatchObject({ x: 75, y: 0, w: 50, h: 50 });
  });

  it("don't cover one that was just pasted", () => {
    const second = put(200, 100, { ...EMPTY_DOC, items: [picture] });
    expect(second).toMatchObject({ x: 424, y: 224, id: 2 });
    expect(put(200, 100, { ...EMPTY_DOC, items: [picture, second] })).toMatchObject({ x: 448, y: 248 });
  });

  it("keep their shape when resized, and the opposite corner in place", () => {
    expect(handlesOf(picture, measure).map((h) => h.name)).toEqual(["nw", "ne", "se", "sw"]);
    const drag = (handle: "nw" | "ne" | "se" | "sw", x: number, y: number) => dragHandle(picture, handle, { x, y }, false, measure);
    expect(drag("se", 800, 210)).toMatchObject({ x: 400, y: 200, w: 400, h: 200 });
    expect(drag("nw", 500, 290)).toMatchObject({ x: 500, y: 250, w: 100, h: 50 });
    expect(drag("ne", 500, 100)).toMatchObject({ x: 400, y: 100, w: 400, h: 200 });
    // Past the other corner it stays small instead of turning over.
    expect(drag("se", 0, 0)).toMatchObject({ x: 400, y: 200, w: 16, h: 8 });
  });

  it("are below blurs, and those below the rest", () => {
    const box = (type: "rect" | "blur", id: number) => ({ ...make(type, 400, 200, 600, 300, { fill: "solid" }), id }) as Item;
    const at = (...items: Item[]) => itemAt(items, { x: 500, y: 250 }, 0, measure)?.id;
    expect(at(box("rect", 3), box("blur", 2), picture)).toBe(3);
    expect(at(box("blur", 2), picture)).toBe(2);
    const plain = { ...box("blur", 4), fill: "none" } as Item;
    expect(at(box("blur", 2), plain), "a solid blur is above the others").toBe(2);
    expect(at(box("rect", 3), box("blur", 2), plain)).toBe(3);
    expect(at(picture, { ...picture, id: 9 })).toBe(9);
  });

  it("move, duplicate and take a shadow, but no color or size", () => {
    const { doc, copies } = addCopies({ ...EMPTY_DOC, items: [picture] }, [picture], 16);
    expect(copies).toMatchObject([{ x: 416, y: 216, file: "picture-1.png", id: 2 }]);
    expect(pictureFiles(doc)).toEqual(["picture-1.png"]);
    const styled = withStyle(picture, { color: "#ff0000", shadow: true });
    expect(styled).toMatchObject({ color: picture.color, shadow: true });
  });

  it("come back from the file, unless they name another one", () => {
    const parse = (change: object) => parseDoc(JSON.stringify({ version: 1, crop: null, items: [{ ...picture, ...change }] }), canvas).items;
    expect(parse({})).toEqual([picture]);
    expect(parse({ shadow: true, size: 9999 })).toEqual([{ ...picture, shadow: true }]);
    for (const file of ["image.png", "../picture-1.png", "picture-1.png/..", "picture-1234.png", 5, undefined]) expect(parse({ file })).toEqual([]);
    expect(parse({ w: 0 })).toEqual([]);
  });
});

describe("the area of a blur", () => {
  const area = (x: number, y: number, w: number, h: number) =>
    blurArea({ type: "blur", id: 1, x, y, w, h, size: 14, color: "#000000", shadow: false, fill: "none" } satisfies BlurItem, { w: 100, h: 80 });

  it("has every pixel in it that the blur touches", () => {
    expect(area(10, 20, 30, 20)).toEqual({ x: 10, y: 20, w: 30, h: 20 });
    expect(area(10.9, 20.5, 30.2, 20)).toEqual({ x: 10, y: 20, w: 32, h: 21 });
  });

  it("ends where the image does", () => {
    expect(area(-5.5, -5, 20, 200)).toEqual({ x: 0, y: 0, w: 15, h: 80 });
    expect(area(90, 70.5, 50, 50)).toEqual({ x: 90, y: 70, w: 10, h: 10 });
    expect(area(100, 10, 20, 20)).toBeNull();
    expect(area(-30, 10, 20, 20)).toBeNull();
  });
});

describe("every type", () => {
  const origin = { x: 0, y: 0 };
  const text = (fill: Style["fill"]) => ({ ...make("text", 100, 100, 100, 100, { fill }), text: "ab" }) as TextItem;

  it("numbers a first step from 1, whatever else is there", () => {
    expect(createItem("step", 2, origin, style, [make("rect", 0, 0, 9, 9)])).toMatchObject({ n: 1 });
  });

  it("draws straight lines and squares with Shift, also up and to the left", () => {
    const line = reshape(createItem("line", 1, origin, style, []), origin, { x: 100, y: 3 }, true) as Extract<Item, { x2: number }>;
    expect(line.y2).toBeCloseTo(0);
    const square = reshape(createItem("rect", 1, origin, style, []), origin, { x: 20, y: -50 }, true);
    expect(square).toMatchObject({ x: 0, y: -50, w: 50, h: 50 });
  });

  it("keeps a step and a picture after a plain click", () => {
    expect(isWorthKeeping(make("step", 5, 5, 5, 5))).toBe(true);
    expect(isWorthKeeping(placePicture("picture-1.png", { w: 9, h: 9 }, EMPTY_DOC, { w: 99, h: 99 }))).toBe(true);
    expect(isWorthKeeping({ ...make("callout", 5, 5, 5, 5), text: "a" } as Item)).toBe(true);
  });

  it("leaves room around a text only on its own box", () => {
    const [plain, solid] = [textBox(text("none"), measure), textBox(text("solid"), measure)];
    expect(plain).toMatchObject({ x: 100, w: 20, h: 10 });
    expect(solid).toEqual({ x: plain.x - 4, y: plain.y - 2, w: plain.w + 8, h: plain.h + 4 });
  });

  it("is caught where it is drawn", () => {
    expect(on(make("arrow", 0, 0, 100, 0), 50, 5)).toBe(true);
    expect(on(make("arrow", 0, 0, 100, 0), 50, 50)).toBe(false);
    expect(on(make("step", 50, 50, 50, 50), 53, 53)).toBe(true);
    expect(on(make("step", 50, 50, 50, 50), 60, 60)).toBe(false);
    expect(on(text("none"), 110, 100)).toBe(true);
    expect(on(text("none"), 200, 100)).toBe(false);
  });

  it("resizes evenly from every corner", () => {
    const r = { x: 10, y: 10, w: 100, h: 50 };
    expect(resizeBox(r, "se", { x: 40, y: 20 }, true)).toEqual({ x: 10, y: 10, w: 30, h: 30 });
    expect(resizeBox(r, "ne", { x: 40, y: 50 }, true)).toEqual({ x: 10, y: 30, w: 30, h: 30 });
    expect(resizeBox(r, "sw", { x: 90, y: 20 }, true)).toEqual({ x: 90, y: 10, w: 20, h: 20 });
    // A side has no other one to be even with.
    expect(resizeBox(r, "e", { x: 40, y: 999 }, true)).toEqual({ x: 10, y: 10, w: 30, h: 50 });
  });

  it("turns either end of a line in steps with Shift", () => {
    const line = make("line", 0, 0, 100, 0);
    const end = dragHandle(line, "end", { x: 50, y: 2 }, true, measure) as Extract<Item, { x2: number }>;
    expect([end.x1, end.y1]).toEqual([0, 0]);
    expect(end.y2).toBeCloseTo(0);
    const start = dragHandle(line, "start", { x: 50, y: 2 }, true, measure) as Extract<Item, { x2: number }>;
    expect(start.y1).toBeCloseTo(0);
    expect([start.x2, start.y2]).toEqual([100, 0]);
  });

  it("has no handles on a stroke, and moves only the tip of a callout by its tip", () => {
    const pen = make("pen", 0, 0, 50, 50);
    expect(handlesOf(pen, measure)).toEqual([]);
    expect(dragHandle(pen, "se", { x: 9, y: 9 }, false, measure)).toBe(pen);
    const callout = make("callout", 0, 0, 50, 50);
    expect(dragHandle(callout, "tip", { x: 7, y: 8 }, false, measure)).toEqual({ ...callout, tx: 7, ty: 8 });
  });

  it("falls back to its own color when none of the items shows one", () => {
    expect(sharedStyle([make("blur", 0, 0, 9, 9)]).style.color).toBe(style.color);
  });

  it("names no files for what isn't a picture", () => {
    expect(pictureFiles({ ...EMPTY_DOC, items: [make("rect", 0, 0, 9, 9)] })).toEqual([]);
  });

  it("opens with its fill, or none if that isn't one", () => {
    const parse = (fill: unknown) =>
      parseDoc(JSON.stringify({ items: [{ ...make("rect", 1, 1, 50, 50), fill }] }), { w: 99, h: 99 }).items[0];
    for (const fill of ["none", "tint", "solid"]) expect(parse(fill)).toMatchObject({ fill });
    for (const fill of ["striped", null, 1]) expect(parse(fill)).toMatchObject({ fill: "none" });
  });
});
