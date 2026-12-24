// What is cut out of a recording. The video itself never changes: the recording's edits.json says
// which parts to leave out. All times are in milliseconds. Pure, so it can be tested.

export interface Range {
  readonly from: number;
  readonly to: number;
}

/** In order, and never touching each other. */
export type Cuts = readonly Range[];

/** About three pictures. What is left between two cuts has to be longer, or it would only flicker. */
export const MIN_PART = 100;

const isSame = (a: Range, b: Range | undefined) => a.from === b?.from && a.to === b.to;

/** Cuts another part out. Returns `cuts` itself if that changes nothing, or would leave nothing. */
export function cutOut(cuts: Cuts, range: Range, length: number): Cuts {
  const from = Math.max(0, Math.round(range.from));
  const to = Math.min(length, Math.round(range.to));
  if (from >= to) return cuts;
  const merged: Range[] = [];
  for (const cut of [...cuts, { from, to }].sort((a, b) => a.from - b.from)) {
    const last = merged.at(-1);
    if (last && cut.from - last.to < MIN_PART) merged[merged.length - 1] = { from: last.from, to: Math.max(last.to, cut.to) };
    else merged.push({ from: cut.from < MIN_PART ? 0 : cut.from, to: cut.to });
  }
  const last = merged.at(-1)!;
  if (length - last.to < MIN_PART) merged[merged.length - 1] = { from: last.from, to: length };
  if (keptParts(merged, length).length === 0) return cuts;
  return merged.length === cuts.length && merged.every((cut, i) => isSame(cut, cuts[i])) ? cuts : merged;
}

/** Cuts out everything before and after a part. */
export function keepOnly(cuts: Cuts, range: Range, length: number): Cuts {
  const before = { from: 0, to: range.from };
  const after = { from: range.to, to: length };
  const result = cutOut(cutOut(cuts, before, length), after, length);
  // Nothing is left of a part that was cut out before.
  return keptParts(result, length).some((part) => part.from < range.to && part.to > range.from) ? result : cuts;
}

/** What isn't cut out. */
export function keptParts(cuts: Cuts, length: number): Range[] {
  const parts: Range[] = [];
  let from = 0;
  for (const cut of cuts) {
    if (cut.from > from) parts.push({ from, to: cut.from });
    from = cut.to;
  }
  if (from < length) parts.push({ from, to: length });
  return parts;
}

export const lengthOf = (parts: readonly Range[]): number => parts.reduce((sum, { from, to }) => sum + to - from, 0);

/** Where to play on from `at`: there, or after the cut it is in. Null: nothing comes after it. */
export function playFrom(cuts: Cuts, at: number, length: number): number | null {
  const next = cuts.find((cut) => at >= cut.from && at < cut.to)?.to ?? at;
  return next < length ? next : null;
}

/** The cuts in a recording's edits.json. What can't be read is left out: it shows then. */
export function parseCuts(json: string | null, length: number): Cuts {
  let saved: unknown;
  try {
    saved = (JSON.parse(json ?? "{}") as { cuts?: unknown } | null)?.cuts;
  } catch {
    return [];
  }
  if (!Array.isArray(saved)) return [];
  return (saved as (Partial<Range> | null)[]).reduce<Cuts>((cuts, cut) => {
    const { from, to } = cut ?? {};
    return typeof from === "number" && typeof to === "number" ? cutOut(cuts, { from, to }, length) : cuts;
  }, []);
}

export const cutsToJson = (cuts: Cuts): string => JSON.stringify({ version: 1, cuts });
