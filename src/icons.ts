import { dashesAlong, type LineStyle } from "./model";

// Minimal inline stroke icons (24x24 grid), rendered with currentColor.
const PATHS = {
  camera: '<path d="M4 8V6a2 2 0 0 1 2-2h2M16 4h2a2 2 0 0 1 2 2v2M20 16v2a2 2 0 0 1-2 2h-2M8 20H6a2 2 0 0 1-2-2v-2"/><circle cx="12" cy="12" r="3.2"/>',
  record: '<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="3.600" fill="currentColor"/>',
  stop: '<circle cx="12" cy="12" r="9"/><rect x="9" y="9" width="6" height="6" rx="0.500" fill="currentColor"/>',
  play: '<path d="M7 4.500v15l12-7.500z" fill="currentColor"/>',
  pause: '<path d="M8.500 5v14M15.500 5v14" stroke-width="3.500"/>',
  sound: '<path d="M4 9.500v5h3.500L12 18.500v-13L7.500 9.500z"/><path d="M15.500 9a4 4 0 0 1 0 6M18 6.500a8 8 0 0 1 0 11"/>',
  muted: '<path d="M4 9.500v5h3.500L12 18.500v-13L7.500 9.500z"/><path d="m16 9.500 5 5M21 9.500l-5 5"/>',
  start: '<path d="M6 4v16M20 12H10M14 8l-4 4 4 4"/>',
  end: '<path d="M18 4v16M4 12h10M10 8l4 4-4 4"/>',
  scissors: '<circle cx="6" cy="6.500" r="2.500"/><circle cx="6" cy="17.500" r="2.500"/><path d="M8.200 8 20 17M8.200 16 20 7"/>',
  keep: '<path d="M8 5H5v14h3M16 5h3v14h-3M9 12h6"/>',
  bookmark: '<path d="M7 3.500h10a1 1 0 0 1 1 1V20.500l-6-4.500-6 4.500V4.500a1 1 0 0 1 1-1z"/>',
  chevron: '<path d="m6 9 6 6 6-6"/>',
  cursor: '<path d="m5 3 14 8-6 2-3 6z"/>',
  arrow: '<path d="M5 19 19 5M10 5h9v9"/>',
  line: '<path d="M5 19 19 5"/>',
  rect: '<rect x="4" y="5" width="16" height="14" rx="1.5"/>',
  ellipse: '<ellipse cx="12" cy="12" rx="9" ry="7"/>',
  pen: '<path d="M4 20c2-6 4-10 6-10s-1 6 1 6 3-4 5-4 1 3 4 3"/>',
  marker: '<path d="m9 11 6 6M8 18l-4 2 2-4 10-11a2.1 2.1 0 0 1 3 3z"/><path d="M13 21h7"/>',
  text: '<path d="M5 7V5h14v2M12 5v14M9 19h6"/>',
  callout: '<path d="M5 4h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-7l-5 5v-5H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z"/>',
  step: '<circle cx="12" cy="12" r="9"/><path d="M10 9.5 12.5 8v8"/>',
  blur: '<path d="M12 3s6 6.5 6 11a6 6 0 0 1-12 0c0-4.500 6-11 6-11z"/><path d="M12 17a3 3 0 0 0 3-3"/>',
  crop: '<path d="M6 2v14a2 2 0 0 0 2 2h14"/><path d="M18 22V8a2 2 0 0 0-2-2H2"/>',
  undo: '<path d="M9 14 4 9l5-5"/><path d="M4 9h10a6 6 0 0 1 0 12h-3"/>',
  redo: '<path d="m15 14 5-5-5-5"/><path d="M20 9H10a6 6 0 0 0 0 12h3"/>',
  copy: '<rect x="9" y="9" width="12" height="12" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>',
  save: '<path d="M12 3v12M7 10l5 5 5-5"/><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/>',
  settings:
    '<path d="M9.7 3.1Q12.0 1.8 14.3 3.1L18.6 5.6Q20.8 6.9 20.8 9.5L20.8 14.5Q20.8 17.1 18.6 18.4L14.3 20.9Q12.0 22.2 9.7 20.9L5.4 18.4Q3.2 17.1 3.2 14.5L3.2 9.5Q3.2 6.9 5.4 5.6z"/><circle cx="12" cy="12" r="3.2"/>',
  image: '<rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="8.500" cy="9.500" r="1.500"/><path d="m4 18 5-5 4 4 3-3 4 4"/>',
  canvas: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M12 8.500v7M8.500 12h7"/>',
  duplicate: '<rect x="8" y="8" width="13" height="13" rx="2"/><path d="M16 8V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h3"/><path d="M14.500 12v5M12 14.500h5"/>',
  front: '<path d="M12 15V4M7 9l5-5 5 5"/><path d="M5 20h14"/>',
  back: '<path d="M12 9v11M7 15l5 5 5-5"/><path d="M5 4h14"/>',
  trash:
    '<path d="M3 6h18"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/><path d="M10 11v6M14 11v6"/>',
  grid: '<rect x="3" y="3" width="7.5" height="7.5" rx="1.5"/><rect x="13.5" y="3" width="7.5" height="7.5" rx="1.5"/><rect x="3" y="13.5" width="7.5" height="7.5" rx="1.5"/><rect x="13.5" y="13.5" width="7.5" height="7.5" rx="1.5"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  minus: '<path d="M5 12h14"/>',
  fit: '<path d="M4 9V5a1 1 0 0 1 1-1h4M15 4h4a1 1 0 0 1 1 1v4M20 15v4a1 1 0 0 1-1 1h-4M9 20H5a1 1 0 0 1-1-1v-4"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  x: '<path d="M18 6 6 18M6 6l12 12"/>',
  keyboard: '<rect x="2.500" y="6" width="19" height="12" rx="2"/><path d="M6.500 10h.010M10 10h.010M13.500 10h.010M17 10h.010M8 14h8"/>',
  agent: '<path d="M12 3.500 13.800 9l5.700 1.800-5.700 1.800L12 18l-1.800-5.400L4.500 10.800 10.200 9z"/><path d="M19 16.500v4M17 18.500h4"/>',
  info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v5.500M12 7.500h.010"/>',
} as const;

export type IconName = keyof typeof PATHS;

export function icon(name: IconName, size = 16): string {
  return `<svg class="icon" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${PATHS[name]}</svg>`;
}

/** A line in a line style, as wide as there is room for: about `width`. */
export function lineSample(lineStyle: LineStyle, width: number): string {
  const dashes = dashesAlong(lineStyle, 6, width).join(" ") || "none";
  return `<svg class="line-sample" viewBox="0 0 ${width} 6" preserveAspectRatio="none" stroke="currentColor" stroke-width="6" stroke-dasharray="${dashes}" aria-hidden="true"><path d="M0 3h${width}"/></svg>`;
}

/** Prepends an icon to every element with a `data-icon` attribute. */
export function hydrateIcons(root: ParentNode = document): void {
  root.querySelectorAll<HTMLElement>("[data-icon]").forEach((el) => {
    const name = el.dataset.icon as IconName;
    if (name in PATHS) el.insertAdjacentHTML("afterbegin", icon(name));
  });
}
