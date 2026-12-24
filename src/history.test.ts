import { expect, it } from "vitest";
import { History } from "./history";

it("goes back and forth", () => {
  const h = new History("a");
  expect([h.canUndo, h.undo(), h.current]).toEqual([false, false, "a"]);
  h.push("b");
  h.push("c");
  expect([h.undo(), h.current, h.undo(), h.current]).toEqual([true, "b", true, "a"]);
  expect([h.redo(), h.current]).toEqual([true, "b"]);
  h.push("d"); // "c" can't be redone any more
  expect([h.canRedo, h.undo(), h.current]).toEqual([false, true, "b"]);
});

it("makes one step of quick changes of the same kind", () => {
  let time = 0;
  const h = new History(0, () => time);
  for (const size of [1, 2, 3]) {
    h.push(size, "size");
    time += 100;
  }
  h.push(4, "color");
  time += 5000;
  h.push(5, "color"); // later: a step of its own
  const back: number[] = [];
  while (h.undo()) back.push(h.current);
  expect(back).toEqual([4, 3, 0]);
});

it("does not merge into a state reached by undo", () => {
  const h = new History(0, () => 0);
  h.push(1, "size");
  h.push(2);
  h.undo();
  h.push(3, "size");
  h.undo();
  expect(h.current).toBe(1);
});

it("forgets the oldest steps, not the newest", () => {
  const h = new History(0);
  for (let i = 1; i <= 250; i++) h.push(i);
  let steps = 0;
  while (h.undo()) steps++;
  expect([steps, h.current]).toEqual([200, 50]);
});
