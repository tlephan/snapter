import { describe, expect, it } from "vitest";
import { cutOut, cutsToJson, keepOnly, keptParts, lengthOf, parseCuts, playFrom, type Cuts } from "./cuts";

const LENGTH = 10_000;
const cuts = (...ranges: [number, number][]): Cuts => ranges.map(([from, to]) => ({ from, to }));
const cut = (before: Cuts, from: number, to: number) => cutOut(before, { from, to }, LENGTH);

describe("cutting out", () => {
  it("keeps the cuts in order, and joins the ones that meet", () => {
    let now = cut([], 4000, 5000.4);
    expect(now).toEqual(cuts([4000, 5000]));
    now = cut(now, 1000, 2000);
    expect(now).toEqual(cuts([1000, 2000], [4000, 5000]));
    expect(cut(now, 1500, 4500)).toEqual(cuts([1000, 5000]));
    expect(cut(now, 500, 6000)).toEqual(cuts([500, 6000]));
    expect(cut(now, 1950, 3950), "what is left between them would only flicker").toEqual(cuts([1000, 5000]));
  });

  it("goes to the end and to the start when almost nothing is left there", () => {
    expect(cut([], -50, 1000)).toEqual(cuts([0, 1000]));
    expect(cut([], 60, 1000)).toEqual(cuts([0, 1000]));
    expect(cut([], 9000, 9950)).toEqual(cuts([9000, LENGTH]));
    expect(cut([], 9000, 20_000)).toEqual(cuts([9000, LENGTH]));
  });

  it("changes nothing when there is nothing to change, or nothing would be left", () => {
    const now = cuts([1000, 5000]);
    expect(cut(now, 2000, 3000)).toBe(now);
    expect(cut(now, 1000, 5000)).toBe(now);
    expect(cut(now, 7000, 7000)).toBe(now);
    expect(cut(now, 0, LENGTH)).toBe(now);
    expect(cut([], 50, LENGTH - 50)).toEqual([]);
  });
});

it("keeps only a part, with the cuts in it", () => {
  const now = cuts([3000, 4000]);
  const keep = (before: Cuts, from: number, to: number) => keepOnly(before, { from, to }, LENGTH);
  expect(keep(now, 2000, 6000)).toEqual(cuts([0, 2000], [3000, 4000], [6000, LENGTH]));
  expect(keep([], 0, 6000)).toEqual(cuts([6000, LENGTH]));
  expect(keep(now, 0, LENGTH)).toBe(now);
  expect(keep(now, 3200, 3800), "that is cut out already").toBe(now);
});

it("knows what is left", () => {
  expect(keptParts([], LENGTH)).toEqual(cuts([0, LENGTH]));
  const left = keptParts(cuts([0, 1000], [4000, 5000], [9000, LENGTH]), LENGTH);
  expect(left).toEqual(cuts([1000, 4000], [5000, 9000]));
  expect([lengthOf(left), lengthOf([])]).toEqual([7000, 0]);
});

it("plays on after a cut", () => {
  const now = cuts([0, 1000], [4000, 5000], [9000, LENGTH]);
  const from = [0, 1000, 4000, 4999, 5000, 9000].map((at) => playFrom(now, at, LENGTH));
  expect(from).toEqual([1000, 1000, 5000, 5000, 5000, null]);
  expect(playFrom([], LENGTH, LENGTH)).toBeNull();
});

describe("edits.json", () => {
  it("comes back as it was", () => {
    const now = cuts([1000, 2000], [4000, 5000]);
    expect(parseCuts(cutsToJson(now), LENGTH)).toEqual(now);
    expect(parseCuts(null, LENGTH)).toEqual([]);
  });

  it("is read as far as it makes sense", () => {
    for (const json of ["", "null", "7", "{", "{}", '{"cuts":5}', '{"items":[]}']) expect(parseCuts(json, LENGTH), json).toEqual([]);
    const json = '{"cuts":[null,{"from":"1"},{"from":4000,"to":5000},{"from":2000,"to":1000},{"from":1000,"to":2000},{"from":0,"to":99999}]}';
    expect(parseCuts(json, LENGTH)).toEqual(cuts([1000, 2000], [4000, 5000]));
  });
});
