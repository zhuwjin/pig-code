export type ReasoningTickerLine = { index: number; text: string };

export const REASONING_TICKER_ROLL_MS = 300;
export const REASONING_TICKER_INTERVAL_MS = 800;
const DRIFT_SKIP_MS = 250;

/**
 * Find the last non-empty line by scanning backwards from the end of `text`
 * without splitting the entire string into an array.
 */
function findLastNonEmptyLine(text: string): { lineStart: number; text: string } | null {
  let end = text.length;
  while (end > 0) {
    const nl = text.lastIndexOf("\n", end - 1);
    const start = nl + 1;
    const value = text.slice(start, end).trim().split(/\s+/).join(" ");
    if (value) return { lineStart: start, text: value };
    end = nl;
  }
  return null;
}

/**
 * O(last line length) ticker lookup keyed by the line's starting character offset.
 * Safe for multi-hundred-KB streaming reasoning blocks.
 */
export function reasoningTickerTail(text: string): ReasoningTickerLine | null {
  const found = findLastNonEmptyLine(text);
  return found ? { index: found.lineStart, text: found.text } : null;
}

export function reasoningTickerLine(text: string): ReasoningTickerLine | null {
  const found = findLastNonEmptyLine(text);
  if (!found) return null;
  let index = 0;
  let pos = 0;
  while (pos < found.lineStart) {
    const next = text.indexOf("\n", pos);
    if (next < 0 || next >= found.lineStart) break;
    index += 1;
    pos = next + 1;
  }
  return { index, text: found.text };
}

export class ReasoningTicker {
  displayed: ReasoningTickerLine | null = null;
  exiting: ReasoningTickerLine | null = null;
  queue: ReasoningTickerLine[] = [];
  rolling = false;
  generation = 0;
  private promotedAt: number | null = null;

  feed(target: ReasoningTickerLine): boolean {
    if (!this.displayed) {
      this.displayed = target;
      return false;
    }
    if (this.displayed.index === target.index) {
      this.displayed = target;
      return false;
    }
    if (this.rolling) {
      const existing = this.queue.findIndex((line) => line.index === target.index);
      if (existing >= 0) this.queue[existing] = target;
      else if (this.queue.length < 2) this.queue.push(target);
      else this.queue[1] = target;
      return false;
    }
    this.promote(target);
    return true;
  }

  fire(generation: number, now: number): boolean {
    if (generation !== this.generation) return false;
    this.exiting = null;
    this.rolling = false;
    if (this.promotedAt !== null && now - this.promotedAt > REASONING_TICKER_INTERVAL_MS + DRIFT_SKIP_MS && this.queue.length > 1) {
      this.queue = this.queue.slice(-1);
    }
    const next = this.queue.shift();
    if (!next) return false;
    this.promote(next);
    return true;
  }

  reset(target: ReasoningTickerLine | null): void {
    this.displayed = target;
    this.exiting = null;
    this.queue = [];
    this.rolling = false;
    this.promotedAt = null;
    this.generation += 1;
  }

  private promote(target: ReasoningTickerLine): void {
    this.exiting = this.displayed;
    this.displayed = target;
    this.rolling = true;
    this.promotedAt = Date.now();
    this.generation += 1;
  }
}
