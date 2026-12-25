// Saves edits a moment after they are made. Nothing the user drew may get lost: a save that fails
// is tried again until it works, and what is still waiting is saved before the app quits.

export interface SaverOptions<T> {
  save: (id: string, value: T) => Promise<void>;
  /** Whether trying again can't help (the capture was deleted). */
  isHopeless: (err: unknown) => boolean;
  /** Called for the first failure in a row, not for every retry. */
  onError: (err: unknown) => void;
  delay?: number;
  retryDelay?: number;
}

export class Saver<T> {
  /** The newest value of each capture that isn't saved yet. */
  private readonly waiting = new Map<string, T>();
  private timer: ReturnType<typeof setTimeout> | undefined;
  private running: Promise<void> | null = null;
  private failing = false;

  constructor(private readonly options: SaverOptions<T>) {}

  change(id: string, value: T): void {
    this.waiting.set(id, value);
    this.schedule(this.options.delay ?? 400);
  }

  /** Drops what waits to be saved for a capture that is being deleted. */
  forget(id: string): void {
    this.waiting.delete(id);
  }

  /** The value that waits to be saved for a capture. */
  peek(id: string): T | undefined {
    return this.waiting.get(id);
  }

  get hasUnsaved(): boolean {
    return this.waiting.size > 0 || this.running !== null;
  }

  /** Saves what is waiting now. Returns whether everything is saved. */
  async flush(): Promise<boolean> {
    clearTimeout(this.timer);
    for (;;) {
      // One pass at a time, so an older value never overtakes a newer one.
      while (this.running) await this.running;
      if (this.waiting.size === 0) return true;
      this.running = this.saveAll().finally(() => (this.running = null));
      await this.running;
      if (this.failing) return false;
    }
  }

  private schedule(delay: number): void {
    clearTimeout(this.timer);
    this.timer = setTimeout(() => void this.flush(), delay);
  }

  private async saveAll(): Promise<void> {
    let failed = false;
    for (const id of [...this.waiting.keys()]) {
      // As it is now: while the one before was saved, it may have changed again, or been dropped.
      if (!this.waiting.has(id)) continue;
      const value = this.waiting.get(id)!;
      this.waiting.delete(id);
      try {
        await this.options.save(id, value);
      } catch (err) {
        if (this.options.isHopeless(err)) continue;
        // Unless something newer came in meanwhile.
        if (!this.waiting.has(id)) this.waiting.set(id, value);
        if (!this.failing && !failed) this.options.onError(err);
        failed = true;
      }
    }
    this.failing = failed;
    if (failed) this.schedule(this.options.retryDelay ?? 3000);
  }
}
