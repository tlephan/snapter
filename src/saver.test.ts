import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Saver } from "./saver";

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

function setup(save: (id: string, value: number) => Promise<void>) {
  const onError = vi.fn();
  const saver = new Saver<number>({ save, onError, isHopeless: (err) => err === "gone", delay: 100, retryDelay: 1000 });
  return { saver, onError };
}

it("saves the newest value once, after a pause", async () => {
  const save = vi.fn(async () => undefined);
  const { saver } = setup(save);
  saver.change("a", 1);
  await vi.advanceTimersByTimeAsync(60);
  saver.change("a", 2);
  await vi.advanceTimersByTimeAsync(60);
  expect(save).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(60);
  expect(save.mock.calls).toEqual([["a", 2]]);
  expect(saver.hasUnsaved).toBe(false);
});

it("tries again until it works, and says so once", async () => {
  let failures = 3;
  const saved: number[] = [];
  const { saver, onError } = setup(async (_, value) => {
    if (failures-- > 0) throw "disk full";
    saved.push(value);
  });
  saver.change("a", 1);
  expect(await saver.flush()).toBe(false);
  saver.change("a", 2);
  await vi.advanceTimersByTimeAsync(5000);
  expect(saved).toEqual([2]);
  expect(onError).toHaveBeenCalledTimes(1);
  expect(await saver.flush()).toBe(true);
});

it("gives up on a capture that is gone", async () => {
  const save = vi.fn(async () => Promise.reject("gone"));
  const { saver, onError } = setup(save);
  saver.change("a", 1);
  expect(await saver.flush()).toBe(true);
  saver.change("b", 1);
  saver.forget("b");
  await vi.advanceTimersByTimeAsync(5000);
  expect(save).toHaveBeenCalledTimes(1);
  expect(onError).not.toHaveBeenCalled();
});

it("never lets an older value overtake a newer one", async () => {
  const saved: number[] = [];
  let finishFirst = () => {};
  const { saver } = setup((_, value) => {
    if (value !== 1) return Promise.resolve(void saved.push(value));
    return new Promise((resolve) => {
      finishFirst = () => resolve(void saved.push(value));
    });
  });
  saver.change("a", 1);
  const first = saver.flush();
  saver.change("a", 2);
  const second = saver.flush();
  finishFirst();
  expect(await first).toBe(true);
  expect(await second).toBe(true);
  expect(saved).toEqual([1, 2]);
});

it("keeps what was changed while an older value failed to save", async () => {
  const tried: number[] = [];
  let failFirst = () => {};
  const { saver } = setup((_, value) => {
    tried.push(value);
    return value === 1 ? new Promise((_, reject) => (failFirst = () => reject("disk full"))) : Promise.resolve();
  });
  saver.change("a", 1);
  const first = saver.flush();
  saver.change("a", 2);
  failFirst();
  expect(await first).toBe(false);
  expect(saver.peek("a")).toBe(2);
  expect(await saver.flush()).toBe(true);
  expect(tried).toEqual([1, 2]);
  expect(saver.peek("a")).toBeUndefined();
});

it("waits 0.4 s before saving, and 3 s before trying again", async () => {
  const save = vi.fn(async () => Promise.reject("disk full"));
  const saver = new Saver<number>({ save, onError: () => undefined, isHopeless: () => false });
  saver.change("a", 1);
  await vi.advanceTimersByTimeAsync(399);
  expect(save).toHaveBeenCalledTimes(0);
  await vi.advanceTimersByTimeAsync(1);
  expect(save).toHaveBeenCalledTimes(1);
  expect(saver.hasUnsaved).toBe(true);
  await vi.advanceTimersByTimeAsync(2999);
  expect(save).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(1);
  expect(save).toHaveBeenCalledTimes(2);
});

it("saves what changed or was dropped while the one before was saved", async () => {
  const saved: [string, number][] = [];
  let finishFirst = () => {};
  const { saver } = setup((id, value) => {
    saved.push([id, value]);
    return id === "a" ? new Promise((resolve) => (finishFirst = resolve)) : Promise.resolve();
  });
  saver.change("a", 1);
  saver.change("b", 1);
  saver.change("c", 1);
  const all = saver.flush();
  saver.change("b", 2);
  saver.forget("c");
  finishFirst();
  expect(await all).toBe(true);
  expect(saved).toEqual([["a", 1], ["b", 2]]);
  expect(saver.hasUnsaved).toBe(false);
});
