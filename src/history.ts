// Undo and redo: a list of states. They share everything that didn't change, so keeping many
// costs little.

const MAX_STEPS = 200;
/** Changes of the same kind within this time (dragging a slider) are one step. */
const MERGE_MS = 800;

export class History<T> {
  private past: T[] = [];
  private future: T[] = [];
  private mergeKey = "";
  private mergeUntil = 0;

  constructor(
    private now: T,
    private readonly clock: () => number = () => performance.now(),
  ) {}

  get current(): T {
    return this.now;
  }
  get canUndo(): boolean {
    return this.past.length > 0;
  }
  get canRedo(): boolean {
    return this.future.length > 0;
  }

  /** Adds a state. With a `mergeKey`, one that quickly follows another of the same key replaces it. */
  push(next: T, mergeKey = ""): void {
    const time = this.clock();
    const merges = mergeKey !== "" && mergeKey === this.mergeKey && time < this.mergeUntil;
    if (!merges) {
      this.past.push(this.now);
      if (this.past.length > MAX_STEPS) this.past.shift();
    }
    this.now = next;
    this.future = [];
    this.mergeKey = mergeKey;
    this.mergeUntil = time + MERGE_MS;
  }

  undo(): boolean {
    return this.step(this.past, this.future);
  }

  redo(): boolean {
    return this.step(this.future, this.past);
  }

  private step(from: T[], to: T[]): boolean {
    if (from.length === 0) return false;
    to.push(this.now);
    this.now = from.pop()!;
    this.mergeKey = "";
    return true;
  }
}
