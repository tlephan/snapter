// The captures on the left or along the bottom, newest first. "All captures" shows them over the
// whole window.

import { previewUrl } from "./api";
import { icon } from "./icons";
import { local } from "./platform";
import { duration, shortDate } from "./time";
import type { CaptureInfo } from "./types";

export interface FilmstripEvents {
  onOpen: (id: string) => void;
  onDelete: (id: string) => void;
  /** To keep it however old it gets, or no longer. */
  onKeep: (id: string, keep: boolean) => void;
  /** Loads the captures from before `id`. */
  loadMore: (id: string) => Promise<CaptureInfo[]>;
  /** Whether they are below each other, so that the up and down keys go along them, too. */
  isColumn: () => boolean;
}

export class Filmstrip {
  private captures: CaptureInfo[] = [];
  private readonly elements = new Map<string, HTMLElement>();
  private current: string | null = null;
  private version = 0;
  private hasMore = false;
  private loading = false;

  constructor(
    private readonly host: HTMLElement,
    private readonly events: FilmstripEvents,
  ) {
    host.addEventListener("click", (e) => {
      const target = e.target as Element;
      const id = target.closest<HTMLElement>(".shot")?.dataset.id;
      if (!id) return;
      if (target.closest(".shot-delete")) events.onDelete(id);
      else if (target.closest(".shot-keep")) events.onKeep(id, !this.info(id)?.keep);
      else events.onOpen(id);
    });
    host.addEventListener("keydown", (e) => this.onKey(e));
    host.addEventListener("scroll", () => void this.loadIfNearEnd(), { passive: true });
    // An ordinary mouse wheel scrolls the row sideways. A column scrolls by itself.
    host.addEventListener(
      "wheel",
      (e) => {
        if (host.scrollHeight > host.clientHeight + 1 || e.deltaY === 0 || e.ctrlKey || e.metaKey) return;
        e.preventDefault();
        host.scrollLeft += e.deltaY;
      },
      { passive: false },
    );
  }

  get isEmpty(): boolean {
    return this.captures.length === 0;
  }

  info(id: string): CaptureInfo | undefined {
    return this.captures.find((c) => c.id === id);
  }

  /** The capture to open when `id` is gone: the one after it, or else the one before. */
  neighbor(id: string): string | null {
    const i = this.captures.findIndex((c) => c.id === id);
    return (this.captures[i + 1] ?? this.captures[i - 1])?.id ?? null;
  }

  fill(captures: CaptureInfo[], pageSize: number): void {
    this.captures = [...captures];
    this.hasMore = captures.length >= pageSize;
    this.elements.clear();
    this.host.replaceChildren(...captures.map((c) => this.build(c, true)));
  }

  /**
   * Adds a capture where it belongs: the newest first, and ids sort by time. The preview of a new
   * one comes later (`refresh`), when it is on disk.
   */
  add(capture: CaptureInfo, hasPreview: boolean): void {
    if (this.info(capture.id)) return;
    const older = this.captures.findIndex((c) => c.id < capture.id);
    const at = older < 0 ? this.captures.length : older;
    this.captures.splice(at, 0, capture);
    this.host.insertBefore(this.build(capture, hasPreview), this.host.children[at] ?? null);
    if (at === 0) this.host.scrollTo({ left: 0, top: 0 });
  }

  remove(id: string): void {
    this.captures = this.captures.filter((c) => c.id !== id);
    this.elements.get(id)?.remove();
    this.elements.delete(id);
    void this.loadIfNearEnd();
  }

  /** Loads the preview of a capture again. */
  refresh(id: string): void {
    const el = this.elements.get(id);
    if (!el) return;
    const image = el.querySelector("img")!;
    image.hidden = false;
    image.src = previewUrl(id, ++this.version);
  }

  /** Shows whether a capture is kept however old it gets. */
  setKept(id: string, keep: boolean): void {
    this.captures = this.captures.map((c) => (c.id === id ? { ...c, keep } : c));
    const button = this.elements.get(id)?.querySelector<HTMLElement>(".shot-keep");
    if (button) this.markKept(button, keep);
  }

  private markKept(button: HTMLElement, keep: boolean): void {
    button.setAttribute("aria-pressed", String(keep));
    button.title = keep ? "Kept when old captures are deleted" : "Keep when old captures are deleted";
  }

  select(id: string | null): void {
    if (this.current) this.mark(this.current, false);
    this.current = id;
    if (!id) return;
    this.mark(id, true);
    this.elements.get(id)?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }

  /** To call when they are shown again, or elsewhere: nothing scrolls while they are hidden. */
  onShown(): void {
    this.select(this.current);
    void this.loadIfNearEnd();
  }

  private mark(id: string, on: boolean): void {
    const el = this.elements.get(id);
    el?.classList.toggle("current", on);
    el?.querySelector(".shot-open")?.setAttribute("aria-current", String(on));
  }

  private build(capture: CaptureInfo, hasPreview: boolean): HTMLElement {
    const el = document.createElement("div");
    el.className = "shot";
    el.dataset.id = capture.id;
    el.setAttribute("role", "listitem");
    const when = shortDate(capture.created);
    const kind = capture.duration !== null ? "Recording" : capture.canvas ? "Canvas" : `${capture.width} × ${capture.height}`;
    const name = capture.title || kind;

    const open = document.createElement("button");
    open.type = "button";
    open.className = "shot-open";
    open.title = `${name}\n${when}`;
    open.setAttribute("aria-label", `${name}, ${when}`);
    const image = document.createElement("img");
    image.alt = "";
    image.loading = "lazy";
    image.decoding = "async";
    image.draggable = false;
    image.hidden = !hasPreview;
    if (hasPreview) image.src = previewUrl(capture.id, this.version);
    const caption = document.createElement("span");
    caption.className = "shot-caption";
    caption.textContent = when;
    open.append(image, caption);
    if (capture.duration !== null) {
      const length = document.createElement("span");
      length.className = "shot-length";
      length.innerHTML = icon("play", 8);
      length.append(duration(capture.duration));
      open.append(length);
      open.setAttribute("aria-label", `Recording: ${name}, ${duration(capture.duration)}, ${when}`);
    }

    const keep = document.createElement("button");
    keep.type = "button";
    keep.className = "shot-keep";
    keep.setAttribute("aria-label", `Keep ${name} when old captures are deleted`);
    keep.innerHTML = icon("bookmark", 12);
    this.markKept(keep, capture.keep);

    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "shot-delete";
    remove.title = local("Move to the Recycle Bin");
    remove.setAttribute("aria-label", local(`Move ${name} to the Recycle Bin`));
    remove.innerHTML = icon("x", 12);
    el.append(open, keep, remove);
    this.elements.set(capture.id, el);
    if (capture.id === this.current) this.mark(capture.id, true);
    return el;
  }

  private onKey(e: KeyboardEvent): void {
    const shot = (e.target as Element).closest<HTMLElement>(".shot");
    if (!shot) return;
    if (e.key === "Delete") {
      e.preventDefault();
      e.stopPropagation();
      // Held down, it would delete one after the other.
      if (e.repeat) return;
      const next = (shot.nextElementSibling ?? shot.previousElementSibling) as HTMLElement | null;
      next?.querySelector<HTMLElement>(".shot-open")?.focus();
      this.events.onDelete(shot.dataset.id!);
      return;
    }
    const column = this.events.isColumn();
    const onward = e.key === "ArrowRight" || (column && e.key === "ArrowDown");
    const back = e.key === "ArrowLeft" || (column && e.key === "ArrowUp");
    const next = onward ? shot.nextElementSibling : back ? shot.previousElementSibling : null;
    if (!next) return;
    e.preventDefault();
    e.stopPropagation();
    next.querySelector<HTMLElement>(".shot-open")?.focus();
  }

  async loadIfNearEnd(): Promise<void> {
    const { host } = this;
    // Hidden, it has no size, and would always seem to be near its end.
    if (host.clientWidth === 0) return;
    const left = host.scrollWidth - host.scrollLeft - host.clientWidth;
    const below = host.scrollHeight - host.scrollTop - host.clientHeight;
    const last = this.captures.at(-1);
    if (!this.hasMore || this.loading || !last || Math.max(left, below) > 600) return;
    this.loading = true;
    try {
      const more = await this.events.loadMore(last.id);
      this.hasMore = more.length > 0;
      const fresh = more.filter((c) => !this.info(c.id));
      this.captures.push(...fresh);
      host.append(...fresh.map((c) => this.build(c, true)));
    } catch {
      this.hasMore = false;
    } finally {
      this.loading = false;
    }
  }
}
