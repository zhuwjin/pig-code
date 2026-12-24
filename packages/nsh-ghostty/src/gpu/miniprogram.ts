/**
 * Mini-Program (微信小程序 / 支付宝小程序 / 字节小程序) WebGL 2 GPU terminal adapter.
 *
 * Mounts onto a `<canvas type="webgl2">` node via {@link WebGL2TerminalRenderer}, consumes strict
 * binary `GHFR` v2 packets (including Color Emoji and Kitty Graphics inline images) from
 * `GhosttySession.gpuPacket()` or a WebSocket stream, and translates Mini-Program touch, scroll,
 * and soft-keyboard events into structured terminal actions.
 */

import { decodeGpuFramePacket, type DecodedGpuScene } from "./packet";
import {
  WebGL2TerminalRenderer,
  type Offscreen2DCanvasFactory,
  type WebGL2ContextLike,
} from "./webgl2";

/** Minimal duck-typed Mini-Program `<canvas type="webgl2">` node obtained via `SelectorQuery.node()`. */
export interface MiniProgramCanvasLike {
  width: number;
  height: number;
  getContext(type: "webgl2", attrs?: Record<string, unknown>): unknown;
}

/** Configuration options for {@link createMiniProgramTerminal}. */
export interface MiniProgramTerminalOptions {
  /** Mini-Program `<canvas type="webgl2">` node. */
  canvas: MiniProgramCanvasLike;
  /** Device pixel ratio (`wx.getWindowInfo().pixelRatio` / `my.getSystemInfoSync().pixelRatio`). */
  pixelRatio?: number;
  /** Monospace font family for glyph rasterization. */
  fontFamily?: string;
  /**
   * Host offscreen 2D canvas factory for WebGL 2 glyph atlas rasterization:
   * - WeChat: `(w, h) => wx.createOffscreenCanvas({ type: "2d", width: w, height: h })`
   * - Alipay: `(w, h) => my.createOffscreenCanvas(w, h)`
   */
  createOffscreenCanvas?: Offscreen2DCanvasFactory;
  /** Callback invoked when user touch / tap / scroll / soft-keyboard input emits an action. */
  onAction?: (action: MiniProgramTerminalAction) => void;
}

/** Minimal normalized touch/tap event payload from Mini-Program WXML / AXML handlers. */
export interface MiniProgramTouchEvent {
  type: "touchstart" | "touchmove" | "touchend" | "tap";
  touches?: Array<{ x?: number; y?: number; clientX?: number; clientY?: number }>;
  changedTouches?: Array<{ x?: number; y?: number; clientX?: number; clientY?: number }>;
  detail?: { x?: number; y?: number };
}

/** Terminal interaction action produced by {@link MiniProgramTerminalAdapter}. */
export type MiniProgramTerminalAction =
  | { type: "focus"; col: number; row: number }
  | { type: "scroll"; deltaLines: number }
  | { type: "zoom"; scale: number }
  | { type: "input"; data: string }
  | { type: "resize"; cols: number; rows: number; width: number; height: number };

/** Active rendering backend for {@link MiniProgramTerminalAdapter} (WebGL 2 GPU). */
export type MiniProgramRenderBackend = "webgl2";

/** Render summary returned after drawing a frame on a Mini-Program WebGL 2 canvas. */
export interface MiniProgramRenderResult {
  backend: MiniProgramRenderBackend;
  revision: number;
  quadCount: number;
  glyphRunCount: number;
  imageCount: number;
  drawCalls: number;
}

/**
 * Pure GPU WebGL 2 Mini-Program terminal surface adapter supporting dual-channel Color Emoji,
 * Kitty Graphics inline images, and touch/keyboard action translation.
 */
export class MiniProgramTerminalAdapter {
  readonly backend: MiniProgramRenderBackend = "webgl2";
  private readonly canvas: MiniProgramCanvasLike;
  private readonly webgl2: WebGL2TerminalRenderer;
  private readonly onAction?: (action: MiniProgramTerminalAction) => void;

  private pixelRatio: number;
  private lastScene: DecodedGpuScene | null = null;
  private touchStartY = 0;
  private touchAccumY = 0;
  private touchMoved = false;
  private pinchStartDist = 0;

  constructor(options: MiniProgramTerminalOptions) {
    this.canvas = options.canvas;
    this.pixelRatio = Math.max(0.5, Math.min(4, options.pixelRatio ?? 1));
    this.onAction = options.onAction;

    const gl = requireWebGL2(options.canvas);
    this.webgl2 = new WebGL2TerminalRenderer(gl, {
      fontFamily: options.fontFamily ?? "Menlo, Consolas, monospace",
      devicePixelRatio: this.pixelRatio,
      createOffscreenCanvas: options.createOffscreenCanvas,
    });
  }

  /** Update canvas dimensions in logical points and emit a `resize` grid calculation action. */
  resize(logicalWidth: number, logicalHeight: number, pixelRatio?: number): void {
    if (pixelRatio !== undefined) {
      this.pixelRatio = Math.max(0.5, Math.min(4, pixelRatio));
      this.webgl2.setDevicePixelRatio(this.pixelRatio);
    }
    const w = Math.max(1, logicalWidth);
    const h = Math.max(1, logicalHeight);
    this.canvas.width = Math.max(1, Math.round(w * this.pixelRatio));
    this.canvas.height = Math.max(1, Math.round(h * this.pixelRatio));

    const cellW = this.lastScene?.cellWidth || 8;
    const lineH = this.lastScene?.lineHeight || 18;
    const pad = this.lastScene?.padding ?? 8;
    const cols = Math.max(1, Math.floor((w - pad * 2) / cellW));
    const rows = Math.max(1, Math.floor((h - pad * 2) / lineH));
    this.onAction?.({ type: "resize", cols, rows, width: w, height: h });
  }

  /** Decode and render a strict binary `GHFR` v2 GPU frame packet. */
  renderPacket(packetBytes: Uint8Array): MiniProgramRenderResult {
    const scene = decodeGpuFramePacket(packetBytes);
    return this.renderScene(scene);
  }

  /** Render a decoded {@link DecodedGpuScene} via WebGL 2 GPU pipeline. */
  renderScene(scene: DecodedGpuScene): MiniProgramRenderResult {
    this.lastScene = scene;

    // Ensure backing store matches logical dimensions * pixelRatio
    const targetW = Math.max(1, Math.round(scene.width * this.pixelRatio));
    const targetH = Math.max(1, Math.round(scene.height * this.pixelRatio));
    if (this.canvas.width !== targetW || this.canvas.height !== targetH) {
      this.canvas.width = targetW;
      this.canvas.height = targetH;
    }

    const stats = this.webgl2.renderScene(scene);
    return {
      backend: "webgl2",
      revision: scene.revision,
      quadCount: stats.quadCount,
      glyphRunCount: scene.glyphRuns.length,
      imageCount: stats.imageCount,
      drawCalls: stats.drawCalls,
    };
  }

  /** Forward Mini-Program `bindtouchstart` / `bindtouchmove` / `bindtouchend` / `bindtap` events. */
  handleTouch(event: MiniProgramTouchEvent): MiniProgramTerminalAction | null {
    const touches = event.touches ?? [];
    if (touches.length >= 2) {
      const dist = touchDistance(touches[0], touches[1]);
      if (event.type === "touchstart" || this.pinchStartDist <= 0) {
        this.pinchStartDist = dist;
        this.touchMoved = true;
        return null;
      }
      if (event.type === "touchmove" && dist > 0 && this.pinchStartDist > 0) {
        const scale = dist / this.pinchStartDist;
        if (Math.abs(scale - 1) >= 0.08) {
          this.pinchStartDist = dist;
          this.touchMoved = true;
          const action: MiniProgramTerminalAction = { type: "zoom", scale };
          this.onAction?.(action);
          return action;
        }
      }
      return null;
    }

    if (event.type === "touchend") {
      this.pinchStartDist = 0;
    }

    const pt = extractTouchPoint(event);
    const cellW = this.lastScene?.cellWidth || 8;
    const lineH = this.lastScene?.lineHeight || 18;
    const pad = this.lastScene?.padding ?? 8;

    if (event.type === "touchstart" && pt) {
      this.touchStartY = pt.y;
      this.touchAccumY = 0;
      this.touchMoved = false;
      this.pinchStartDist = 0;
      return null;
    }

    if (event.type === "touchmove" && pt) {
      const dy = pt.y - this.touchStartY;
      this.touchStartY = pt.y;
      this.touchAccumY += dy;
      if (Math.abs(this.touchAccumY) >= lineH) {
        const lines = Math.trunc(-this.touchAccumY / lineH);
        this.touchAccumY += lines * lineH;
        this.touchMoved = true;
        if (lines !== 0) {
          const action: MiniProgramTerminalAction = { type: "scroll", deltaLines: lines };
          this.onAction?.(action);
          return action;
        }
      }
      return null;
    }

    if ((event.type === "tap" || (event.type === "touchend" && !this.touchMoved)) && pt) {
      const col = Math.max(0, Math.floor((pt.x - pad) / cellW));
      const row = Math.max(0, Math.floor((pt.y - pad) / lineH));
      const action: MiniProgramTerminalAction = { type: "focus", col, row };
      this.onAction?.(action);
      return action;
    }

    return null;
  }

  /** Forward Mini-Program hidden `<input>` soft-keyboard text commits or special key sequences. */
  handleKeyboardInput(text: string): MiniProgramTerminalAction | null {
    if (!text) return null;
    const action: MiniProgramTerminalAction = { type: "input", data: text };
    this.onAction?.(action);
    return action;
  }

  /** Forward a Mini-Program virtual key bar button (e.g. `"Ctrl+C"`, `"Tab"`, `"Esc"`, `"Up"`). */
  handleVirtualKey(
    key:
      | "Ctrl+C"
      | "Ctrl+D"
      | "Ctrl+L"
      | "Tab"
      | "Esc"
      | "Enter"
      | "Up"
      | "Down"
      | "Left"
      | "Right",
  ): MiniProgramTerminalAction {
    const map: Record<typeof key, string> = {
      "Ctrl+C": "\x03",
      "Ctrl+D": "\x04",
      "Ctrl+L": "\x0c",
      Tab: "\t",
      Esc: "\x1b",
      Enter: "\r",
      Up: "\x1b[A",
      Down: "\x1b[B",
      Right: "\x1b[C",
      Left: "\x1b[D",
    };
    const action: MiniProgramTerminalAction = { type: "input", data: map[key] };
    this.onAction?.(action);
    return action;
  }

  /** Clean up GPU resources when the Mini-Program page unmounts (`onUnload`). */
  dispose(): void {
    this.webgl2.dispose();
    this.lastScene = null;
  }
}

/** Ergonomic factory creating a {@link MiniProgramTerminalAdapter}. */
export function createMiniProgramTerminal(
  options: MiniProgramTerminalOptions,
): MiniProgramTerminalAdapter {
  return new MiniProgramTerminalAdapter(options);
}

function requireWebGL2(canvas: MiniProgramCanvasLike): WebGL2ContextLike {
  let ctx: WebGL2ContextLike | null = null;
  try {
    ctx = (canvas.getContext("webgl2", {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      preserveDrawingBuffer: false,
    }) || canvas.getContext("webgl2")) as WebGL2ContextLike | null;
  } catch (err) {
    const detail = err instanceof Error ? err.message : String(err);
    throw new Error(
      `MiniProgramTerminalAdapter: failed to acquire WebGL 2 context (${detail}); ensure <canvas type="webgl2"> is used`,
    );
  }
  if (!ctx || typeof ctx.drawArraysInstanced !== "function") {
    throw new Error(
      'MiniProgramTerminalAdapter: WebGL 2 context is unavailable (ensure <canvas type="webgl2"> is used)',
    );
  }
  return ctx;
}

function extractTouchPoint(event: MiniProgramTouchEvent): { x: number; y: number } | null {
  const first = event.touches?.[0] ?? event.changedTouches?.[0];
  if (first) {
    const x = first.x ?? first.clientX;
    const y = first.y ?? first.clientY;
    if (typeof x === "number" && typeof y === "number") return { x, y };
  }
  if (event.detail && typeof event.detail.x === "number" && typeof event.detail.y === "number") {
    return { x: event.detail.x, y: event.detail.y };
  }
  return null;
}

function touchDistance(
  a: { x?: number; y?: number; clientX?: number; clientY?: number },
  b: { x?: number; y?: number; clientX?: number; clientY?: number },
): number {
  const ax = a.x ?? a.clientX ?? 0;
  const ay = a.y ?? a.clientY ?? 0;
  const bx = b.x ?? b.clientX ?? 0;
  const by = b.y ?? b.clientY ?? 0;
  return Math.hypot(bx - ax, by - ay);
}
