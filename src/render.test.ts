import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EMPTY_DOC, SIZE_RANGE, createItem, reshape, type BlurItem, type DrawnType, type Item, type PictureItem, type Style } from "./model";
import { BlurCache, drawItems, flatten, measure, textOn, thumbnail, type DrawOptions, type Images } from "./render";
import { bitmap, fakeContext, offscreen, pixels, stubCanvas } from "./test-page";

const blur: BlurItem = { type: "blur", id: 1, x: 10.4, y: 20, w: 30, h: 20.2, size: 10, color: "#000000", shadow: false, fill: "none" };
const picture: PictureItem = { type: "picture", id: 2, x: 0, y: 0, w: 50, h: 50, size: 30, color: "#000000", shadow: false, file: "picture-1.png" };
const images = { image: { name: "capture" }, pictures: new Map() } as unknown as Images;

describe("BlurCache", () => {
  const image = images.image;
  const make = () => vi.fn(() => ({}) as OffscreenCanvas);

  it("makes the squares of a blur once", () => {
    const cache = new BlurCache();
    const [first, again] = [make(), make()];
    const squares = cache.squares(blur, image, [picture], first);
    // Every frame has a new list, of the same pictures.
    expect(cache.squares(blur, image, [picture], again)).toBe(squares);
    expect(again).not.toHaveBeenCalled();
  });

  it("makes them again when anything they show has changed", () => {
    const cache = new BlurCache();
    cache.squares(blur, image, [picture], make());
    const changes: [BlurItem, ImageBitmap, PictureItem[]][] = [
      [{ ...blur, size: 20 }, image, [picture]],
      [blur, {} as ImageBitmap, [picture]],
      [blur, image, [{ ...picture, x: 5 }]],
      [blur, image, [picture, { ...picture, id: 3 }]],
      [blur, image, []],
    ];
    for (const [item, on, below] of changes) {
      const again = make();
      cache.squares(item, on, below, again);
      expect(again).toHaveBeenCalledOnce();
    }
  });
});

describe("a blur", () => {
  /** What was drawn on the canvas that is given to `drawItems`: how, and where. */
  let drawn: [string, ...number[]][];

  class Context {
    globalCompositeOperation = "source-over";
    private readonly saved: string[] = [];
    constructor(readonly canvas: unknown, private readonly log?: [string, ...number[]][]) {}
    save() {
      this.saved.push(this.globalCompositeOperation);
    }
    restore() {
      this.globalCompositeOperation = this.saved.pop()!;
    }
    fillRect(...at: number[]) {
      this.log?.push([`fill ${this.globalCompositeOperation}`, ...at]);
    }
    drawImage(_: unknown, ...at: number[]) {
      this.log?.push([`draw ${this.globalCompositeOperation}`, ...at.slice(-4)]);
    }
  }
  const draw = (items: Item[], options = {}) => {
    const ctx = new Context(null, drawn) as unknown as CanvasRenderingContext2D;
    drawItems(ctx, images, { w: 100, h: 100 }, items, { scale: 1, ...options });
  };

  beforeEach(() => {
    drawn = [];
    vi.stubGlobal(
      "OffscreenCanvas",
      class {
        private readonly context = new Context(this);
        getContext = () => this.context;
      },
    );
  });
  afterEach(() => vi.unstubAllGlobals());

  it("takes the place of what it hides, also where the picture is see-through", () => {
    draw([blur]);
    // In whole pixels, all around it.
    const area = [10, 20, 31, 21];
    expect(drawn).toEqual([
      ["fill destination-out", ...area],
      ["draw lighter", ...area],
    ]);
  });

  it("covers it on the screen, where nothing is see-through", () => {
    draw([blur], { backdrop: "#ffffff" });
    expect(drawn).toEqual([["draw source-over", 10, 20, 31, 21]]);
  });

  it("that is solid is a box with nothing of the image in it", () => {
    draw([{ ...blur, fill: "solid" }]);
    expect(drawn).toEqual([["fill source-over", 10, 20, 31, 21]]);
  });

  it("never takes the place of a solid one, which would show what that hides", () => {
    const solid: BlurItem = { ...blur, id: 3, fill: "solid" };
    for (const items of [[solid, blur], [blur, solid]]) {
      drawn = [];
      draw(items);
      expect(drawn.at(-1)).toEqual(["fill source-over", 10, 20, 31, 21]);
      expect(drawn).toHaveLength(3);
    }
  });
});

describe("each item", () => {
  const style: Style = { color: "#112233", shadow: false, size: 10, fill: "none", lineStyle: "solid" };
  const make = (type: DrawnType, change: Partial<Style> = {}, to = { x: 110, y: 60 }): Item => {
    const from = { x: 10, y: 10 };
    const item = reshape(createItem(type, 1, from, { ...style, ...change }, []), from, to, false);
    return "text" in item ? { ...item, text: "Hello" } : item;
  };
  const draw = (items: Item[], options: Partial<DrawOptions> = {}, on = images) => {
    const fake = fakeContext();
    drawItems(fake.ctx, on, { w: 200, h: 100 }, items, { scale: 1, ...options });
    return fake;
  };

  beforeEach(stubCanvas);
  afterEach(() => vi.unstubAllGlobals());

  it("draws something, and leaves the canvas as it was", () => {
    for (const type of Object.keys(SIZE_RANGE) as DrawnType[]) {
      const { ctx, calls } = draw([make(type)]);
      expect(calls.some((c) => ["fill", "stroke", "fillText", "drawImage"].includes(c.name)), type).toBe(true);
      expect(ctx.globalCompositeOperation, type).toBe("source-over");
      expect(ctx.globalAlpha, type).toBe(1);
    }
  });

  it("has a shadow only if it should, larger when enlarged", () => {
    const blurOf = (shadow: boolean, scale: number) => draw([make("line", { shadow })], { scale }).of("stroke")[0]!.with.shadowBlur;
    expect(blurOf(false, 1)).toBeUndefined();
    expect(blurOf(true, 2)).toBe(2 * (blurOf(true, 1) as number));
  });

  it("draws an arrow in one go, with a piece for every dash", () => {
    const pieces = (item: Item) => draw([item]).of("closePath").length;
    expect(pieces(make("arrow"))).toBe(1);
    expect(pieces(make("arrow", { lineStyle: "dash", size: 4 }))).toBeGreaterThan(1);
    // Too short to have a direction.
    expect(draw([make("arrow", {}, { x: 10, y: 10 })]).of("fill")).toHaveLength(0);
  });

  it("rounds the ends of solid lines only", () => {
    for (const type of ["line", "pen"] as const) {
      expect(draw([make(type)]).of("stroke")[0]!.with.lineCap, type).toBe("round");
      expect(draw([make(type, { lineStyle: "dash" })]).of("stroke")[0]!.with.lineCap, type).toBe("butt");
    }
  });

  it("fills a shape lightly under its outline, or solid without one", () => {
    const drawn = (type: "rect" | "ellipse", fill: Style["fill"]) => draw([make(type, { fill, shadow: true })]);
    for (const type of ["rect", "ellipse"] as const) {
      expect(drawn(type, "none").of("fill"), type).toHaveLength(0);
      expect(drawn(type, "tint").of("fill")[0]!.with, type).toMatchObject({ globalAlpha: 0.22, shadowColor: "transparent" });
      expect(drawn(type, "tint").of("stroke"), type).toHaveLength(1);
      expect(drawn(type, "solid").of("fill")[0]!.with, type).toMatchObject({ globalAlpha: 1 });
      expect(drawn(type, "solid").of("stroke"), type).toHaveLength(0);
    }
    expect(drawn("rect", "none").of("roundRect")).toHaveLength(1);
    expect(drawn("ellipse", "none").of("ellipse")).toHaveLength(1);
  });

  it("curves a stroke through its points, and lets text show under a highlight", () => {
    const pen = { ...make("pen"), points: [0, 0, 10, 0, 20, 10, 30, 10] } as Item;
    expect(draw([pen]).of("quadraticCurveTo").map((c) => c.args)).toEqual([[10, 0, 15, 5], [20, 10, 25, 10]]);
    expect(draw([make("marker")]).of("stroke").map((c) => c.with.globalCompositeOperation)).toEqual(["multiply", "source-over"]);
  });

  it("puts a text on a box only when it is solid, in a color that can be read there", () => {
    const text = (fill: Style["fill"], shadow = false) => draw([make("text", { fill, shadow })]);
    expect(text("none").of("roundRect")).toHaveLength(0);
    expect(text("none").of("fillText")[0]!.with.fillStyle).toBe("#112233");
    expect(text("none").of("fillText")[0]!.with.shadowBlur).toBeUndefined();
    expect(text("none", true).of("fillText")[0]!.with.shadowOffsetX).toBe(0);
    expect(text("solid").of("roundRect")).toHaveLength(1);
    expect(text("solid").of("fillText")[0]!.with.fillStyle).toBe("#ffffff");
  });

  it("leaves out the text that is being typed", () => {
    for (const type of ["text", "callout"] as const) {
      expect(draw([make(type)], { typing: 2 }).of("fillText"), type).toHaveLength(1);
      expect(draw([make(type)], { typing: 1 }).of("fillText"), type).toHaveLength(0);
    }
  });

  it("gives a callout a tail only if it points outside its bubble", () => {
    const callout = make("callout") as Extract<Item, { type: "callout" }>;
    const tail = (tx: number, ty: number) => draw([{ ...callout, x: 100, y: 50, tx, ty }]).of("lineTo").length > 0;
    expect(tail(100, 50)).toBe(false);
    for (const [tx, ty] of [[0, 50], [199, 50], [100, 0], [100, 99]] as const) expect(tail(tx, ty), `${tx}, ${ty}`).toBe(true);
  });

  it("makes long step numbers smaller", () => {
    const font = (n: number) => draw([{ ...make("step"), n } as Item]).of("fillText")[0]!.with.font;
    expect(font(1)).toBe(font(99));
    expect(font(100)).not.toBe(font(99));
  });

  it("shows where a picture was when its file is gone", () => {
    const there: Images = { ...images, pictures: new Map([[picture.file, bitmap(50, 50)]]) };
    expect(draw([picture], {}, there).of("drawImage")).toHaveLength(1);
    expect(draw([picture]).of("drawImage")).toHaveLength(0);
    expect(draw([picture]).of("fillRect")[0]!.args).toEqual([0, 0, 50, 50]);
  });

  it("blurs the pictures below as well, and nothing beside the image", () => {
    draw([blur, { ...picture, shadow: true }]);
    expect(offscreen[0]!.of("translate")[0]!.args).toEqual([-10, -20]);
    expect(offscreen[0]!.of("fillRect")).toHaveLength(1);
    expect(draw([{ ...blur, x: 500 }]).calls).toEqual([]);
  });

  it("averages a large area in steps, down to one square for each `size`", () => {
    draw([{ ...blur, x: 0, y: 0, w: 200, h: 100, size: 10 }]);
    expect(offscreen.map((c) => [c.width, c.height])).toEqual([[100, 50], [50, 25], [25, 13], [20, 10]]);
  });

  it("uses the squares it kept, if it may", () => {
    const blurs = new BlurCache();
    draw([blur], { blurs });
    const made = offscreen.length;
    draw([blur], { blurs });
    expect(offscreen).toHaveLength(made);
    draw([blur]);
    expect(offscreen.length).toBeGreaterThan(made);
  });
});

describe("a finished picture", () => {
  beforeEach(stubCanvas);
  afterEach(() => vi.unstubAllGlobals());
  const source = pixels(800, 400);
  const crop = { x: 100, y: 50, w: 300, h: 200 };

  it("is the capture itself when nothing was done to it", () => {
    expect(flatten(source, images, EMPTY_DOC)).toBe(source);
  });

  it("has the size of the crop", () => {
    expect(flatten(source, images, { ...EMPTY_DOC, crop })).toMatchObject({ width: 300, height: 200 });
    expect(offscreen[0]!.of("putImageData")[0]!.args.slice(1)).toEqual([-100, -50]);
    expect(flatten(source, images, { ...EMPTY_DOC, items: [blur] })).toMatchObject({ width: 800, height: 400 });
  });

  it("has a small preview, never larger than the picture", () => {
    expect(thumbnail({ w: 800, h: 400 }, images, EMPTY_DOC)).toMatchObject({ width: 360, height: 180 });
    expect(thumbnail({ w: 400, h: 800 }, images, EMPTY_DOC)).toMatchObject({ width: 120, height: 240 });
    expect(thumbnail({ w: 800, h: 400 }, images, { ...EMPTY_DOC, crop: { ...crop, w: 30, h: 20 } })).toMatchObject({ width: 30, height: 20 });
    expect(thumbnail({ w: 9000, h: 1 }, images, EMPTY_DOC)).toMatchObject({ width: 360, height: 1 });
  });

  it("measures the widest line of a text, and leaves room for an empty one", () => {
    expect(measure("ab\nabcd", 20)).toEqual({ w: 40, h: 50 });
    expect(measure("", 20)).toEqual({ w: 6, h: 25 });
  });

  it("writes in black on light colors, in white on dark ones", () => {
    for (const color of ["#ffffff", "#ffc800"]) expect(textOn(color), color).toBe("#1a1a1a");
    for (const color of ["#000000", "#1e7be0", "#e5322d"]) expect(textOn(color), color).toBe("#ffffff");
  });
});
