// The editor's tools, and the color, size and so on each one was last used with.

import type { IconName } from "./icons";
import { SIZE_RANGE, hasColor, isLineStyle, type DrawnType, type Fill, type LineStyle, type Style } from "./model";

export type ToolName = "select" | DrawnType | "crop";

export interface Tool {
  name: ToolName;
  label: string;
  /** `KeyboardEvent.key`, lower case. */
  key: string;
  icon: IconName;
  hint: string;
}

export const TOOLS: readonly Tool[] = [
  { name: "select", label: "Select", key: "v", icon: "cursor", hint: "Click something to change it, or drag around several. Shift adds to them." },
  { name: "arrow", label: "Arrow", key: "a", icon: "arrow", hint: "Drag toward what you want to point at. Shift keeps it straight." },
  { name: "text", label: "Text", key: "t", icon: "text", hint: "Click where the text goes. Esc or a click elsewhere ends it." },
  { name: "callout", label: "Callout", key: "c", icon: "callout", hint: "Press on what you want to explain, drag to where the text goes." },
  { name: "rect", label: "Box", key: "r", icon: "rect", hint: "Drag from corner to corner. Shift makes a square." },
  { name: "ellipse", label: "Ellipse", key: "o", icon: "ellipse", hint: "Drag from corner to corner. Shift makes a circle." },
  { name: "line", label: "Line", key: "l", icon: "line", hint: "Drag from end to end. Shift keeps it straight." },
  { name: "pen", label: "Pen", key: "p", icon: "pen", hint: "Draw freely. Shift draws a straight line." },
  { name: "marker", label: "Highlight", key: "h", icon: "marker", hint: "Drag over text. Shift keeps it straight." },
  { name: "step", label: "Step", key: "n", icon: "step", hint: "Click to place 1, 2, 3 and so on." },
  { name: "blur", label: "Blur", key: "b", icon: "blur", hint: "Drag over what nobody should read. For a password, Solid is safer." },
  { name: "crop", label: "Crop", key: "x", icon: "crop", hint: "Drag the edges, then press Enter." },
];

export const PALETTE: readonly { color: string; name: string }[] = [
  { color: "#e5322d", name: "Red" },
  { color: "#f5821f", name: "Orange" },
  { color: "#ffc800", name: "Yellow" },
  { color: "#2fa84f", name: "Green" },
  { color: "#1e7be0", name: "Blue" },
  { color: "#7a4de8", name: "Purple" },
  { color: "#e83e8c", name: "Pink" },
  { color: "#ffffff", name: "White" },
  { color: "#8a8a8a", name: "Gray" },
  { color: "#1f1f1f", name: "Black" },
];

export const LINE_STYLES: readonly { lineStyle: LineStyle; name: string }[] = [
  { lineStyle: "solid", name: "Solid" },
  { lineStyle: "dash", name: "Dashed" },
  { lineStyle: "dot", name: "Dotted" },
  { lineStyle: "dot-dash", name: "Dot and dash" },
  { lineStyle: "dash-dot-dot", name: "Dash and two dots" },
];

export type Styles = Record<DrawnType, Style>;

const RED = "#e5322d";
const style = (size: number, color = RED, fill: Fill = "none", shadow = true): Style => ({ size, color, fill, shadow, lineStyle: "solid" });

export const DEFAULT_STYLES: Styles = {
  arrow: style(8),
  line: style(5),
  rect: style(5),
  ellipse: style(5),
  pen: style(5),
  marker: style(28, "#ffe600", "none", false),
  text: style(32),
  callout: style(26, "#1e7be0"),
  step: style(44),
  blur: style(14, RED, "none", false),
};

/** The styles kept from last time (`tools` in config.json), with defaults for what isn't valid. */
export function parseStyles(saved: unknown): Styles {
  const from = (typeof saved === "object" && saved !== null ? saved : {}) as Record<string, Partial<Style> | undefined>;
  const result = { ...DEFAULT_STYLES };
  for (const type of Object.keys(DEFAULT_STYLES) as DrawnType[]) {
    const s = from[type];
    if (typeof s !== "object" || s === null) continue;
    const base = DEFAULT_STYLES[type];
    const [min, max] = SIZE_RANGE[type];
    result[type] = {
      size: typeof s.size === "number" && s.size >= min && s.size <= max ? s.size : base.size,
      color: hasColor(type) && typeof s.color === "string" && /^#[0-9a-f]{6}$/i.test(s.color) ? s.color : base.color,
      fill: s.fill === "none" || s.fill === "tint" || s.fill === "solid" ? s.fill : base.fill,
      shadow: typeof s.shadow === "boolean" ? s.shadow : base.shadow,
      lineStyle: isLineStyle(s.lineStyle) ? s.lineStyle : base.lineStyle,
    };
  }
  return result;
}
