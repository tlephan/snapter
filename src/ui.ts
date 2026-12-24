export function byId<T extends HTMLElement = HTMLElement>(id: string): T {
  const el = document.getElementById(id);
  if (!el) throw new Error(`#${id} is missing from index.html`);
  return el as T;
}

export interface ToastOptions {
  kind?: "info" | "error";
  action?: string;
  onAction?: () => void;
  duration?: number;
}

/** Small transient message at the bottom of the window, optionally with an action. */
export function toast(message: string, opts: ToastOptions = {}): void {
  const host = byId("toasts");
  const el = document.createElement("div");
  el.className = `toast ${opts.kind ?? "info"}`;
  el.setAttribute("role", opts.kind === "error" ? "alert" : "status");
  const text = document.createElement("span");
  text.textContent = message;
  el.append(text);

  let timer = 0;
  const close = () => {
    clearTimeout(timer);
    el.classList.add("leaving");
    window.setTimeout(() => el.remove(), 160);
  };
  if (opts.action) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "toast-action";
    button.textContent = opts.action;
    button.addEventListener("click", () => {
      close();
      opts.onAction?.();
    });
    el.append(button);
  }
  host.append(el);
  while (host.children.length > 3) host.firstElementChild?.remove();
  timer = window.setTimeout(close, opts.duration ?? (opts.kind === "error" ? 8000 : 3500));
}

/** Marks the pressed button of a group of choices (`.seg`). */
export function setChoice(group: HTMLElement, value: string): void {
  for (const button of group.querySelectorAll<HTMLButtonElement>("button")) {
    button.setAttribute("aria-pressed", String(button.dataset.value === value));
  }
}

export function onChoice(group: HTMLElement, f: (value: string) => void): void {
  group.addEventListener("click", (e) => {
    const value = (e.target as Element).closest<HTMLButtonElement>("button")?.dataset.value;
    if (value !== undefined) f(value);
  });
}
