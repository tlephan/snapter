import { expect, it } from "vitest";
import { DASHES, SIZE_RANGE, type DrawnType } from "./model";
import { DEFAULT_STYLES, LINE_STYLES, TOOLS, parseStyles } from "./tools";

it("gives every tool its own key", () => {
  expect(new Set(TOOLS.map((t) => t.key)).size).toBe(TOOLS.length);
  const drawing = TOOLS.map((t) => t.name).filter((n) => n !== "select" && n !== "crop");
  expect(drawing.sort()).toEqual(Object.keys(DEFAULT_STYLES).sort());
});

it("offers every line style", () => {
  expect(LINE_STYLES.map((s) => s.lineStyle).sort()).toEqual(Object.keys(DASHES).sort());
});

it("starts within the limits", () => {
  for (const [type, style] of Object.entries(DEFAULT_STYLES)) {
    const [min, max] = SIZE_RANGE[type as DrawnType];
    expect(style.size, type).toBeGreaterThanOrEqual(min);
    expect(style.size, type).toBeLessThanOrEqual(max);
  }
});

it("keeps saved styles and replaces broken ones", () => {
  const mine = {
    ...DEFAULT_STYLES,
    arrow: { ...DEFAULT_STYLES.arrow, size: 12, color: "#00ff00", shadow: false, lineStyle: "dash" },
    marker: { ...DEFAULT_STYLES.marker, lineStyle: "dot" },
  };
  expect(parseStyles(JSON.parse(JSON.stringify(mine)))).toEqual(mine);
  for (const bad of [null, undefined, "x", 5, []]) expect(parseStyles(bad)).toEqual(DEFAULT_STYLES);
  const broken = { arrow: { size: 9999, color: "red", shadow: "yes" }, marker: { lineStyle: "wavy" }, text: null, other: {} };
  expect(parseStyles(broken)).toEqual(DEFAULT_STYLES);
});
