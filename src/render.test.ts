import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BlurItem, Item, PictureItem } from "./model";
import { BlurCache, drawItems, type Images } from "./render";

const blur: BlurItem = { type: "blur", id: 1, x: 10.4, y: 20, w: 30, h: 20.2, size: 10, color: "#000000", shadow: false };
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
});
