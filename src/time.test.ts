import { expect, it } from "vitest";
import { shortDate } from "./time";

it("says less the closer it is", () => {
  const now = new Date(2026, 11, 24, 0, 30);
  const at = (...args: [number, number, number, number, number]) => shortDate(new Date(...args).getTime(), now);
  const time = new Date(2026, 11, 24, 0, 5).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  expect(at(2026, 11, 24, 0, 5)).toBe(time);
  expect(at(2026, 11, 23, 23, 59)).toMatch(/^Yesterday /);
  expect(at(2026, 11, 3, 0, 5)).not.toContain("2026");
  expect(at(2025, 11, 23, 0, 5)).toContain("2025");
});
