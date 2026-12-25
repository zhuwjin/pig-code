import { cleanup, computed, effect, reduceMotion, signal, untracked } from "nsh";
import type { TextViewBlock, TextViewDocument, TextViewInline } from "nsh/base";

/** Minimum steady pacing floor (UTF-16 code units / second) while streaming. */
const MIN_CHARS_PER_SEC = 75;
/** Target catch-up horizon (seconds): larger bursts accelerate proportionally. */
const CATCHUP_SECONDS = 0.16;
/** Maximum trailing soft fade-in window width (UTF-16 code units). */
const FADE_TRAIL_MAX = 20;
/** Time constant (seconds) for newly revealed characters to finish fading in to 100%. */
const SETTLE_SECONDS = 0.2;
/** Minimum fade-in settle speed (chars/sec) so pauses fade out briskly and crisply. */
const MIN_SETTLE_PER_SEC = 60;
/** If a burst exceeds this backlog, fast-forward close to the tail so long replays stay responsive. */
const MAX_SMOOTH_BACKLOG = 1200;
const FAST_FORWARD_TAIL = 200;
/** Existing text longer than this on first mount is assumed to be an already-streamed message (no replay). */
const INITIAL_REPLAY_LIMIT = 24;

/** Stepped alpha bands from oldest (closest to settled) to newest (leading edge). */
const FADE_BAND_ALPHAS = [0.84, 0.66, 0.48, 0.30, 0.14] as const;

export interface SmoothStreamState {
  shown: number;
  settled: number;
  carry: number;
  settleCarry: number;
  lastTarget: string;
}

export function createInitialSmoothStreamState(initialTarget: string, streaming: boolean): SmoothStreamState {
  const startShown = !streaming || initialTarget.length > INITIAL_REPLAY_LIMIT
    ? initialTarget.length
    : 0;
  return {
    shown: startShown,
    settled: startShown,
    carry: 0,
    settleCarry: 0,
    lastTarget: initialTarget,
  };
}

/**
 * Advances a two-cursor smooth streaming reveal state by one frame (`dtMs`):
 * - `shown` reveals incoming text smoothly at display VSync cadence;
 * - `settled` trails slightly behind `shown` so the leading edge fades in
 *   softly and finishes fading to 100% opacity even during network pauses.
 */
export function advanceSmoothStream(
  state: SmoothStreamState,
  target: string,
  streaming: boolean,
  dtMs: number,
  reducedMotion: boolean,
): { state: SmoothStreamState; active: boolean } {
  if (reducedMotion || !streaming) {
    return {
      state: {
        shown: target.length,
        settled: target.length,
        carry: 0,
        settleCarry: 0,
        lastTarget: target,
      },
      active: false,
    };
  }

  // Non-monotonic edit or message replacement: snap cleanly.
  if (
    target.length < state.shown ||
    (state.shown > 0 && !target.startsWith(state.lastTarget.slice(0, state.shown)))
  ) {
    return {
      state: {
        shown: target.length,
        settled: target.length,
        carry: 0,
        settleCarry: 0,
        lastTarget: target,
      },
      active: false,
    };
  }

  let shown = state.shown;
  let settled = Math.min(state.settled, shown);
  let carry = state.carry;
  let settleCarry = state.settleCarry;
  const clampedDt = Math.max(4, Math.min(50, dtMs));

  const backlog = target.length - shown;
  if (backlog > 0) {
    if (backlog > MAX_SMOOTH_BACKLOG) {
      shown = target.length - FAST_FORWARD_TAIL;
      settled = Math.max(settled, shown - FADE_TRAIL_MAX);
      carry = 0;
    }

    const remaining = target.length - shown;
    const charsPerSec = Math.max(MIN_CHARS_PER_SEC, remaining / CATCHUP_SECONDS);
    const total = carry + (charsPerSec * clampedDt) / 1000;
    const step = Math.floor(total);
    carry = total - step;

    let nextShown = Math.min(target.length, shown + step);
    // Never split a UTF-16 surrogate pair (emoji / astral CJK characters).
    if (nextShown > shown && nextShown < target.length) {
      const prevCode = target.charCodeAt(nextShown - 1);
      if (prevCode >= 0xd800 && prevCode <= 0xdbff) {
        nextShown += 1;
      }
    }
    shown = nextShown;
    if (shown >= target.length) carry = 0;
  } else {
    carry = 0;
  }

  // Keep the fading trail bounded to FADE_TRAIL_MAX and glide `settled` toward `shown`.
  if (shown - settled > FADE_TRAIL_MAX) {
    settled = shown - FADE_TRAIL_MAX;
    settleCarry = 0;
  }
  const trail = shown - settled;
  if (trail > 0) {
    const settleRate = Math.max(MIN_SETTLE_PER_SEC, trail / SETTLE_SECONDS);
    const totalSettle = settleCarry + (settleRate * clampedDt) / 1000;
    const settleStep = Math.floor(totalSettle);
    settleCarry = totalSettle - settleStep;
    let nextSettled = Math.min(shown, settled + settleStep);
    if (nextSettled > settled && nextSettled < shown) {
      const prevCode = target.charCodeAt(nextSettled - 1);
      if (prevCode >= 0xd800 && prevCode <= 0xdbff) {
        nextSettled += 1;
      }
    }
    settled = Math.min(shown, nextSettled);
    if (settled >= shown) settleCarry = 0;
  } else {
    settleCarry = 0;
  }

  const active = shown < target.length || settled < shown;
  return {
    state: {
      shown,
      settled,
      carry: active ? carry : 0,
      settleCarry: active ? settleCarry : 0,
      lastTarget: target,
    },
    active,
  };
}

/** Converts a `#rgb` or `#rrggbb` foreground color + alpha `[0..1]` into `#rrggbbaa`. */
export function hexWithAlpha(hex: string, alpha: number): string {
  const cleaned = hex.trim();
  let r = "d4";
  let g = "d4";
  let b = "d4";
  if (/^#[0-9a-fA-F]{6}$/.test(cleaned)) {
    r = cleaned.slice(1, 3);
    g = cleaned.slice(3, 5);
    b = cleaned.slice(5, 7);
  } else if (/^#[0-9a-fA-F]{8}$/.test(cleaned)) {
    r = cleaned.slice(1, 3);
    g = cleaned.slice(3, 5);
    b = cleaned.slice(5, 7);
  } else if (/^#[0-9a-fA-F]{3}$/.test(cleaned)) {
    r = cleaned[1] + cleaned[1];
    g = cleaned[2] + cleaned[2];
    b = cleaned[3] + cleaned[3];
  }
  const clamped = Math.max(0, Math.min(1, alpha));
  const a = Math.round(clamped * 255).toString(16).padStart(2, "0");
  return `#${r}${g}${b}${a}`;
}

function splitTrailingTextIntoFadeSpans(
  text: string,
  fadeChars: number,
  consumedFromEnd: number,
  totalFadeChars: number,
  foregroundHex: string,
): TextViewInline[] {
  const len = text.length;
  if (len === 0 || fadeChars <= 0) {
    return [{ type: "text", text }];
  }
  let splitAt = Math.max(0, len - fadeChars);
  // Keep surrogate pairs intact at the split boundary.
  if (splitAt > 0 && splitAt < len) {
    const prevCode = text.charCodeAt(splitAt - 1);
    if (prevCode >= 0xd800 && prevCode <= 0xdbff) {
      splitAt -= 1;
    }
  }

  const out: TextViewInline[] = [];
  if (splitAt > 0) {
    out.push({ type: "text", text: text.slice(0, splitAt) });
  }

  const bandCount = FADE_BAND_ALPHAS.length;
  let pos = splitAt;
  while (pos < len) {
    // Distance from the absolute end of the fading trail: 0 = newest char, totalFadeChars - 1 = oldest fading char.
    const distFromEnd = consumedFromEnd + (len - 1 - pos);
    const ratioFromOldest = 1 - Math.min(1, distFromEnd / Math.max(1, totalFadeChars));
    const bandIndex = Math.min(bandCount - 1, Math.max(0, Math.floor(ratioFromOldest * bandCount)));

    let runEnd = pos + 1;
    while (runEnd < len) {
      // Never split a surrogate pair between bands.
      const prevCode = text.charCodeAt(runEnd - 1);
      if (prevCode >= 0xd800 && prevCode <= 0xdbff) {
        runEnd += 1;
        continue;
      }
      const nextDist = consumedFromEnd + (len - 1 - runEnd);
      const nextRatio = 1 - Math.min(1, nextDist / Math.max(1, totalFadeChars));
      const nextBand = Math.min(bandCount - 1, Math.max(0, Math.floor(nextRatio * bandCount)));
      if (nextBand !== bandIndex) break;
      runEnd += 1;
    }

    const alpha = FADE_BAND_ALPHAS[bandIndex];
    out.push({
      type: "textStyle",
      color: hexWithAlpha(foregroundHex, alpha),
      content: [{ type: "text", text: text.slice(pos, runEnd) }],
    });
    pos = runEnd;
  }

  return out;
}

function fadeTrailingInlines(
  inlines: TextViewInline[],
  state: { remaining: number; consumed: number; total: number },
  foregroundHex: string,
): TextViewInline[] {
  if (state.remaining <= 0 || inlines.length === 0) return inlines;
  const result = [...inlines];
  for (let i = result.length - 1; i >= 0 && state.remaining > 0; i -= 1) {
    const node = result[i];
    if (node.type === "text") {
      if (!node.text) continue;
      const take = Math.min(state.remaining, node.text.length);
      const replacement = splitTrailingTextIntoFadeSpans(
        node.text,
        take,
        state.consumed,
        state.total,
        foregroundHex,
      );
      state.remaining -= take;
      state.consumed += take;
      result.splice(i, 1, ...replacement);
    } else if (
      node.type === "strong" ||
      node.type === "emphasis" ||
      node.type === "strikethrough" ||
      node.type === "underline" ||
      node.type === "superscript" ||
      node.type === "subscript" ||
      node.type === "small" ||
      node.type === "link"
    ) {
      const updated = fadeTrailingInlines(node.content, state, foregroundHex);
      if (updated !== node.content) {
        result[i] = { ...node, content: updated };
      }
    } else {
      // Stop fading before code spans, images, math, or line breaks so non-text
      // leaves keep crisp native styling.
      break;
    }
  }
  return result;
}

function fadeLastBlock(
  blocks: TextViewBlock[],
  fadeChars: number,
  foregroundHex: string,
): TextViewBlock[] {
  if (blocks.length === 0 || fadeChars <= 0) return blocks;
  const lastIndex = blocks.length - 1;
  const last = blocks[lastIndex];
  const state = { remaining: fadeChars, consumed: 0, total: fadeChars };

  if (last.type === "paragraph" || last.type === "heading") {
    const nextContent = fadeTrailingInlines(last.content, state, foregroundHex);
    if (nextContent === last.content) return blocks;
    const nextBlocks = [...blocks];
    nextBlocks[lastIndex] = { ...last, content: nextContent };
    return nextBlocks;
  }
  if (last.type === "blockquote" || last.type === "details") {
    const nextChildren = fadeLastBlock(last.children, fadeChars, foregroundHex);
    if (nextChildren === last.children) return blocks;
    const nextBlocks = [...blocks];
    nextBlocks[lastIndex] = { ...last, children: nextChildren };
    return nextBlocks;
  }
  if (last.type === "list" && last.items.length > 0) {
    const itemIndex = last.items.length - 1;
    const lastItem = last.items[itemIndex];
    const nextChildren = fadeLastBlock(lastItem.children, fadeChars, foregroundHex);
    if (nextChildren === lastItem.children) return blocks;
    const nextItems = [...last.items];
    nextItems[itemIndex] = { ...lastItem, children: nextChildren };
    const nextBlocks = [...blocks];
    nextBlocks[lastIndex] = { ...last, items: nextItems };
    return nextBlocks;
  }
  return blocks;
}

/**
 * Applies a soft trailing alpha gradient to the last `fadeChars` characters of
 * the final text block in a parsed `TextViewDocument` without mutating Markdown
 * source syntax.
 */
export function applyTrailingFadeToDocument(
  doc: TextViewDocument,
  fadeChars: number,
  foregroundHex: string,
): TextViewDocument {
  if (fadeChars <= 0 || doc.blocks.length === 0) return doc;
  const nextBlocks = fadeLastBlock(doc.blocks, fadeChars, foregroundHex);
  if (nextBlocks === doc.blocks) return doc;
  return { ...doc, blocks: nextBlocks };
}

export interface SmoothStreamingCursor {
  readonly text: () => string;
  readonly fadeChars: () => number;
}

/**
 * Returns reactive `text()` and `fadeChars()` accessors that smoothly reveal
 * appended text at display VSync cadence with a soft fading leading edge while
 * `streaming()` is true, snapping immediately on completion or `reduceMotion()`.
 *
 * Writes its internal signal exclusively inside `requestAnimationFrame` (never
 * synchronously inside an `effect`) and stops scheduling frames as soon as both
 * `shown` and `settled` catch up, incurring zero idle wakeups.
 */
export function createSmoothStreamingCursor(
  text: () => string,
  streaming: () => boolean,
): SmoothStreamingCursor {
  const initialText = untracked(text);
  const initialStreaming = untracked(streaming);
  let cursor = createInitialSmoothStreamState(initialText, initialStreaming);
  const frameState = signal<{ shown: number; settled: number }>({
    shown: cursor.shown,
    settled: cursor.settled,
  });
  let targetText = initialText;
  let isStreamingNow = initialStreaming;
  let rafId: number | undefined;
  let lastFrameMs: number | null = null;

  const stopLoop = () => {
    if (rafId !== undefined) {
      cancelAnimationFrame(rafId);
      rafId = undefined;
    }
    lastFrameMs = null;
  };

  const tick = (nowMs: number) => {
    rafId = undefined;
    const dtMs = lastFrameMs === null ? 16.67 : nowMs - lastFrameMs;
    lastFrameMs = nowMs;

    const result = advanceSmoothStream(cursor, targetText, isStreamingNow, dtMs, reduceMotion());
    cursor = result.state;
    const prev = untracked(frameState);
    if (prev.shown !== cursor.shown || prev.settled !== cursor.settled) {
      frameState.set({ shown: cursor.shown, settled: cursor.settled });
    }
    if (result.active) {
      rafId = requestAnimationFrame(tick);
    } else {
      lastFrameMs = null;
    }
  };

  effect(() => {
    const nextText = text();
    const nextStreaming = streaming();
    const reduced = reduceMotion();
    targetText = nextText;
    isStreamingNow = nextStreaming;

    if (!nextStreaming || reduced) {
      stopLoop();
      cursor = {
        shown: nextText.length,
        settled: nextText.length,
        carry: 0,
        settleCarry: 0,
        lastTarget: nextText,
      };
      return;
    }

    if (
      nextText.length < cursor.shown ||
      (cursor.shown > 0 && !nextText.startsWith(cursor.lastTarget.slice(0, cursor.shown)))
    ) {
      cursor = {
        shown: nextText.length,
        settled: nextText.length,
        carry: 0,
        settleCarry: 0,
        lastTarget: nextText,
      };
      stopLoop();
      queueMicrotask(() => {
        const prev = untracked(frameState);
        if (prev.shown !== cursor.shown || prev.settled !== cursor.settled) {
          frameState.set({ shown: cursor.shown, settled: cursor.settled });
        }
      });
      return;
    }

    if ((cursor.shown < nextText.length || cursor.settled < cursor.shown) && rafId === undefined) {
      lastFrameMs = null;
      rafId = requestAnimationFrame(tick);
    }
  });

  cleanup(stopLoop);

  const displayedText = computed(() => {
    const full = text();
    if (!streaming() || reduceMotion()) return full;
    const { shown } = frameState();
    if (shown >= full.length) return full;
    return full.slice(0, shown);
  });

  const fadeChars = computed(() => {
    if (!streaming() || reduceMotion()) return 0;
    const { shown, settled } = frameState();
    return Math.max(0, shown - settled);
  });

  return { text: displayedText, fadeChars };
}

export function createSmoothStreamingText(
  text: () => string,
  streaming: () => boolean,
): () => string {
  return createSmoothStreamingCursor(text, streaming).text;
}
