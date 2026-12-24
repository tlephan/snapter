// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { hydrateIcons, lineSample } from "./icons";
import { byId, onChoice, setChoice, toast } from "./ui";

beforeEach(() => {
  vi.useFakeTimers();
  document.body.innerHTML = '<div id="toasts"></div><div id="seg"><button data-value="a"><b>A</b></button><button data-value="b"></button><button></button></div>';
});
afterEach(() => void vi.useRealTimers());

it("says which element is missing", () => {
  expect(byId("seg")).toBeInstanceOf(HTMLElement);
  expect(() => byId("nope")).toThrow("#nope is missing from index.html");
});

it("shows a message for a while, an error for longer", () => {
  toast("Saved");
  toast("Broken", { kind: "error" });
  toast("Brief", { duration: 100 });
  const shown = () => [...byId("toasts").children].map((el) => `${el.getAttribute("role")}: ${el.textContent}`);
  expect(shown()).toEqual(["status: Saved", "alert: Broken", "status: Brief"]);
  vi.advanceTimersByTime(300);
  expect(shown()).toHaveLength(2);
  vi.advanceTimersByTime(3500);
  expect(shown()).toEqual(["alert: Broken"]);
  vi.advanceTimersByTime(8000);
  expect(shown()).toEqual([]);
});

it("keeps the last three messages", () => {
  for (const text of ["1", "2", "3", "4"]) toast(text);
  expect(byId("toasts").textContent).toBe("234");
});

it("closes with its button, which may do something", () => {
  const onAction = vi.fn();
  toast("a", { action: "Do it", onAction });
  toast("b", { action: "Fine" });
  for (const button of byId("toasts").querySelectorAll("button")) button.click();
  vi.advanceTimersByTime(200);
  expect(onAction).toHaveBeenCalledOnce();
  expect(byId("toasts").children).toHaveLength(0);
});

it("marks and tells the choice of a group", () => {
  const chosen = vi.fn();
  onChoice(byId("seg"), chosen);
  setChoice(byId("seg"), "b");
  expect([...byId("seg").children].map((el) => el.getAttribute("aria-pressed"))).toEqual(["false", "true", "false"]);
  byId("seg").querySelector("b")!.click();
  byId("seg").click();
  byId("seg").querySelector<HTMLElement>("button:last-child")!.click();
  expect(chosen.mock.calls).toEqual([["a"]]);
});

it("puts icons where the page asks for them", () => {
  document.body.innerHTML = '<i data-icon="x"></i><i data-icon="unknown"></i><i></i>';
  hydrateIcons();
  expect([...document.body.children].map((el) => el.querySelectorAll("svg.icon").length)).toEqual([1, 0, 0]);
  expect(lineSample("solid", 100)).toContain('stroke-dasharray="none"');
  expect(lineSample("dash", 100)).toMatch(/stroke-dasharray="[\d. ]+"/);
});
