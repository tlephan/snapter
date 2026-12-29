// The open recording: plays it, and says what is cut out of it. The part between the two handles on
// the timeline can be cut out, or be all that is kept. The page then plays the video as it will be
// saved, without the parts that are cut out.

import { cutOut, keepOnly, keptParts, lengthOf, parseCuts, playFrom, type Cuts, type Range } from "./cuts";
import { History } from "./history";
import { icon } from "./icons";
import { duration } from "./time";
import type { Pixels } from "./types";
import { byId } from "./ui";

/** Milliseconds from one picture to the next: recordings have 30 a second. */
export const FRAME = 1000 / 30;

export interface PlayerEvents {
  /** The cuts changed, and have to be saved. */
  onEdit: () => void;
  onChange: () => void;
  onError: () => void;
}

type Edge = keyof Range;

export class Player {
  private readonly video = byId<HTMLVideoElement>("video");
  private readonly timeline = byId("timeline");
  /** 0 while no recording is open. */
  private length = 0;
  private history = new History<Cuts>([]);
  /** What is between the two handles. */
  private range: Range = { from: 0, to: 0 };
  /** The time that is shown. The video may still be on its way there. */
  private at = 0;
  /** The last place that was asked for while the video was looking for another one. */
  private next: number | null = null;
  /** What the marks of the cuts on the timeline were made from. */
  private shown: { cuts: Cuts; length: number } | null = null;

  constructor(private readonly events: PlayerEvents) {
    const { video, timeline } = this;
    video.addEventListener("click", () => this.toggle());
    for (const name of ["play", "pause", "ended"]) video.addEventListener(name, () => this.showButtons());
    video.addEventListener("play", () => this.follow());
    video.addEventListener("seeked", () => {
      const { next } = this;
      this.next = null;
      if (next !== null) this.seek(next);
    });
    video.addEventListener("error", () => {
      // Closing takes the video away, which is no error.
      if (this.isOpen) events.onError();
    });
    byId("btn-play").addEventListener("click", () => this.toggle());
    byId("btn-mute").addEventListener("click", () => {
      video.muted = !video.muted;
      this.showButtons();
    });
    timeline.addEventListener("pointerdown", (e) => this.drag(e));
  }

  get isOpen(): boolean {
    return this.length > 0;
  }
  get cuts(): Cuts {
    return this.history.current;
  }
  /** The parts to save, as Rust wants them. Without any, it is the whole recording. */
  get keep(): [number, number][] {
    return this.cuts.length === 0 ? [] : keptParts(this.cuts, this.length).map(({ from, to }) => [from, to]);
  }
  /** How long it is without what is cut out. */
  get keptLength(): number {
    return lengthOf(keptParts(this.cuts, this.length));
  }
  get selection(): Range {
    return this.range;
  }
  get canCutOut(): boolean {
    return cutOut(this.cuts, this.range, this.length) !== this.cuts;
  }
  get canKeepOnly(): boolean {
    return keepOnly(this.cuts, this.range, this.length) !== this.cuts;
  }
  get canUndo(): boolean {
    return this.isOpen && this.history.canUndo;
  }
  get canRedo(): boolean {
    return this.isOpen && this.history.canRedo;
  }

  open(url: string, length: number, json: string | null): void {
    this.length = length;
    this.history = new History<Cuts>(parseCuts(json, length));
    this.next = null;
    this.video.src = url;
    byId("player").hidden = false;
    this.selectAll();
    this.seek(playFrom(this.cuts, 0, length) ?? 0);
    this.showButtons();
  }

  close(): void {
    if (!this.isOpen) return;
    this.length = 0;
    this.pause();
    this.video.removeAttribute("src");
    this.video.load();
    byId("player").hidden = true;
    this.events.onChange();
  }

  /* ---------------------------------------------------------------- playing */

  toggle(): void {
    if (!this.isOpen) return;
    if (!this.video.paused) return this.pause();
    // At the end, it starts again.
    const from = playFrom(this.cuts, this.at + FRAME, this.length) === null ? 0 : this.at;
    this.seek(playFrom(this.cuts, from, this.length) ?? 0);
    this.video.play().catch(() => this.showButtons());
  }

  pause(): void {
    this.video.pause();
  }

  seek(to: number): void {
    this.at = Math.min(Math.max(0, to), this.length);
    // One at a time: the pointer moves faster than the video can follow.
    if (this.video.seeking) this.next = this.at;
    else this.video.currentTime = this.at / 1000;
    this.showTime();
  }

  step(by: number): void {
    this.pause();
    this.seek(this.at + by);
  }

  /** Keeps up with the video while it plays, and leaves out what is cut out. */
  private follow(): void {
    requestAnimationFrame(() => {
      const { video } = this;
      if (!this.isOpen || video.paused) return;
      if (!video.seeking) {
        this.at = video.currentTime * 1000;
        const next = playFrom(this.cuts, this.at, this.length);
        if (next === null) this.pause();
        else if (next > this.at) this.seek(next);
        this.showTime();
      }
      this.follow();
    });
  }

  /* ---------------------------------------------------------------- cutting */

  /** Puts one end of the selection where the video is. */
  setEdge(edge: Edge, at = this.at): void {
    if (!this.isOpen) return;
    const time = Math.min(Math.max(0, at), this.length);
    const { from, to } = this.range;
    // Past the other end, it takes that along.
    this.range = edge === "from" ? { from: time, to: time < to ? to : this.length } : { from: time > from ? from : 0, to: time };
    this.showRange();
  }

  selectAll(): void {
    this.range = { from: 0, to: this.length };
    this.showRange();
  }

  cutOut(): void {
    this.edit(cutOut(this.cuts, this.range, this.length));
  }

  keepOnly(): void {
    this.edit(keepOnly(this.cuts, this.range, this.length));
  }

  restore(): void {
    if (this.cuts.length > 0) this.edit([]);
  }

  undo(): void {
    if (this.canUndo && this.history.undo()) this.changed();
  }

  redo(): void {
    if (this.canRedo && this.history.redo()) this.changed();
  }

  private edit(cuts: Cuts): void {
    if (!this.isOpen || cuts === this.cuts) return;
    this.history.push(cuts);
    this.changed();
  }

  private changed(): void {
    // For the next cut, which is somewhere else.
    this.selectAll();
    this.events.onEdit();
  }

  /** The picture that is shown now, in full size. Null while there is none. */
  picture(): Pixels | null {
    const { videoWidth: width, videoHeight: height } = this.video;
    if (!this.isOpen || width === 0) return null;
    const ctx = new OffscreenCanvas(width, height).getContext("2d", { willReadFrequently: true })!;
    ctx.drawImage(this.video, 0, 0);
    return { width, height, data: ctx.getImageData(0, 0, width, height).data };
  }

  /* ---------------------------------------------------------------- the timeline */

  private drag(e: PointerEvent): void {
    if (e.button !== 0 || !this.isOpen) return;
    const { timeline, video } = this;
    const edge = (e.target as Element).closest<HTMLElement>("[data-edge]")?.dataset.edge as Edge | undefined;
    const goesOn = !video.paused;
    this.pause();
    // Measured once: the timeline keeps its place while the pointer is held, and asking again on
    // every move would lay out the page each time.
    const box = timeline.getBoundingClientRect();
    const move = (e: PointerEvent) => {
      const at = ((e.clientX - box.left) / box.width) * this.length;
      if (edge) {
        // They can't pass each other.
        const { from, to } = this.range;
        this.setEdge(edge, edge === "from" ? Math.min(at, to - FRAME) : Math.max(at, from + FRAME));
      }
      this.seek(edge ? this.range[edge] : at);
    };
    const stop = () => {
      timeline.removeEventListener("pointermove", move);
      timeline.removeEventListener("pointerup", stop);
      timeline.removeEventListener("pointercancel", stop);
      if (goesOn && !edge) this.toggle();
    };
    timeline.setPointerCapture(e.pointerId);
    timeline.addEventListener("pointermove", move);
    timeline.addEventListener("pointerup", stop);
    timeline.addEventListener("pointercancel", stop);
    // A press on a handle alone moves nothing.
    if (!edge) move(e);
  }

  private place(name: string, time: number): void {
    this.timeline.style.setProperty(name, `${(time / this.length) * 100}%`);
  }

  private showTime(): void {
    if (!this.isOpen) return;
    this.place("--at", this.at);
    const text = `${duration(this.at, true)} / ${duration(this.length, true)}`;
    byId("time").textContent = text;
    this.timeline.setAttribute("aria-valuenow", String(Math.round(this.at)));
    this.timeline.setAttribute("aria-valuemax", String(this.length));
    this.timeline.setAttribute("aria-valuetext", text);
  }

  private showRange(): void {
    this.place("--from", this.range.from);
    this.place("--to", this.range.to);
    // Dragging an end of the selection comes here on every move, and changes no cut.
    if (this.shown?.cuts !== this.cuts || this.shown.length !== this.length) {
      this.shown = { cuts: this.cuts, length: this.length };
      byId("timeline-cuts").replaceChildren(
        ...this.cuts.map(({ from, to }) => {
          const el = document.createElement("i");
          el.title = `Cut out: ${duration(from, true)} to ${duration(to, true)}`;
          el.style.left = `${(from / this.length) * 100}%`;
          el.style.width = `${((to - from) / this.length) * 100}%`;
          return el;
        }),
      );
    }
    this.events.onChange();
  }

  private showButtons(): void {
    const { paused, muted } = this.video;
    const show = (id: string, name: Parameters<typeof icon>[0], label: string) => {
      const button = byId(id);
      button.innerHTML = icon(name);
      button.title = label;
      button.setAttribute("aria-label", label);
    };
    show("btn-play", paused ? "play" : "pause", paused ? "Play (Space)" : "Pause (Space)");
    show("btn-mute", muted ? "muted" : "sound", muted ? "Sound on" : "Sound off");
  }
}
