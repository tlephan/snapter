import { expect, it } from "vitest";
import { duration, shortDate } from "./time";

it("says less the closer it is", () => {
  const now = new Date(2026, 11, 24, 0, 30);
  const at = (...args: [number, number, number, number, number]) => shortDate(new Date(...args).getTime(), now);
  const time = new Date(2026, 11, 24, 0, 5).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  expect(at(2026, 11, 24, 0, 5)).toBe(time);
  expect(at(2026, 11, 23, 23, 59)).toMatch(/^Yesterday /);
  expect(at(2026, 11, 3, 0, 5)).not.toContain("2026");
  expect(at(2025, 11, 23, 0, 5)).toContain("2025");
});

it("says how long something takes", () => {
  expect([0, 7_460, 59_999, 750_000, 3_723_000].map((ms) => duration(ms))).toEqual(["0:00", "0:07", "0:59", "12:30", "1:02:03"]);
  expect([0, 7_460, 59_999, 3_723_100].map((ms) => duration(ms, true))).toEqual(["0:00.0", "0:07.4", "0:59.9", "1:02:03.1"]);
  // 200 ms that come out of a division a little too small.
  expect(duration(199.99999999999997, true)).toBe("0:00.2");
});
