// @vitest-environment happy-dom
import { expect, it, vi } from "vitest";
import { api } from "./api";
import { openPage } from "./test-page";

const start = vi.hoisted(() => vi.fn(async () => undefined));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => undefined) }));
vi.mock("./app", () => ({ App: class { start = start; } }));

it("starts the app, and logs what nobody caught", async () => {
  openPage();
  const log = vi.spyOn(api, "log").mockResolvedValue(undefined);
  await import("./main");
  expect(start).toHaveBeenCalledOnce();
  expect(document.querySelectorAll("#btn-capture svg")).toHaveLength(1);
  window.dispatchEvent(Object.assign(new Event("error"), { message: "oops", filename: "a.js", lineno: 1, colno: 2 }));
  const stackless = Object.assign(new Error("no stack"));
  Object.defineProperty(stackless, "stack", { value: undefined });
  for (const reason of [new Error("broken"), stackless, "just text"]) {
    window.dispatchEvent(Object.assign(new Event("unhandledrejection"), { reason }));
  }
  const messages = log.mock.calls.map((c) => c[1]);
  expect(messages[0]).toBe("oops (a.js:1:2)");
  expect(messages[1]).toMatch(/^unhandled rejection: broken\nError: broken/);
  expect(messages.slice(2)).toEqual(["unhandled rejection: no stack\n", "unhandled rejection: just text"]);
});
