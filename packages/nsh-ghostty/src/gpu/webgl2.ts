/**
 * Pure-TypeScript WebGL 2 instanced GPU terminal renderer.
 *
 * Uses the exact same GLSL ES 3.00 shaders as `native/src/gpu/shaders.rs` and consumes binary
 * `GHFR` v2 packets decoded by `decodeGpuFramePacket` (uploading `scene.quadBytes` directly
 * to the GPU instance VBO with zero JS object marshaling!):
 * - **Pass 1**: Instanced quads (backgrounds, highlights, analytic underlines, cursor, scrollbar).
 * - **Pass 2**: Instanced dual-mode glyphs (alpha-tinted text + full-color RGBA Color Emoji).
 * - **Pass 3**: Kitty Graphics inline RGBA textures rendered across all 3 Z-layers
 *   (`BelowBackground`, `BelowText`, `AboveText`).
 *
 * **Zero `window` / `document` globals**: accepts a duck-typed `WebGL2ContextLike` and an
 * `Offscreen2DCanvasFactory` so it runs identically in browsers AND WeChat / Alipay / ByteDance
 * Mini-Programs (`<canvas type="webgl2">` + `wx.createOffscreenCanvas` / `my.createOffscreenCanvas`).
 */

import {
  GLYPH_FLAG,
  GPU_QUAD_STRIDE_BYTES,
  IMAGE_LAYER,
  decodeGpuFramePacket,
  type DecodedGpuScene,
  type GpuImageLayer,
} from "./packet";

/** GLSL ES 3.00 vertex shader for Pass 1 (instanced quads). Matches `QUAD_VERT_GLES3` in Rust. */
export const QUAD_VERT_GLES3 = `#version 300 es
precision highp float;
precision highp int;

uniform vec4 u_viewport;

layout(location = 0) in vec4 a_rect;
layout(location = 1) in vec4 a_color;
layout(location = 2) in uint a_kind;
layout(location = 3) in vec3 a_params;

out vec4 v_color;
out vec2 v_local_px;
out vec2 v_size_px;
flat out uint v_kind;
flat out vec3 v_params;

vec2 unit_quad(int idx) {
    if (idx == 0) return vec2(0.0, 0.0);
    if (idx == 1) return vec2(1.0, 0.0);
    if (idx == 2) return vec2(0.0, 1.0);
    if (idx == 3) return vec2(0.0, 1.0);
    if (idx == 4) return vec2(1.0, 0.0);
    return vec2(1.0, 1.0);
}

void main() {
    vec2 uv = unit_quad(gl_VertexID);
    vec2 pos = a_rect.xy + uv * a_rect.zw;
    vec2 inv_size = vec2(1.0 / max(u_viewport.x, 1.0), 1.0 / max(u_viewport.y, 1.0));
    vec2 ndc = vec2(
        pos.x * inv_size.x * 2.0 - 1.0,
        1.0 - pos.y * inv_size.y * 2.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_color = a_color;
    v_local_px = uv * a_rect.zw;
    v_size_px = a_rect.zw;
    v_kind = a_kind;
    v_params = a_params;
}
`;

/** GLSL ES 3.00 fragment shader for Pass 1 (instanced quads + analytic underlines). */
export const QUAD_FRAG_GLES3 = `#version 300 es
precision highp float;
precision highp int;

uniform vec4 u_viewport;

in vec4 v_color;
in vec2 v_local_px;
in vec2 v_size_px;
flat in uint v_kind;
flat in vec3 v_params;

out vec4 frag_color;

float rounded_box_sdf(vec2 p, vec2 half_size, float radius) {
    vec2 q = abs(p) - half_size + vec2(radius);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2(0.0))) - radius;
}

void main() {
    float scale = max(u_viewport.z, 1.0);
    float aa = 0.65 / scale;
    vec2 p = v_local_px;
    vec2 sz = v_size_px;
    float cov = 1.0;

    if (v_kind == 1u) {
        float t = max(v_params.x, 1.0);
        float d_edge = min(min(p.x, sz.x - p.x), min(p.y, sz.y - p.y));
        cov = 1.0 - smoothstep(t - aa, t + aa, d_edge);
    } else if (v_kind == 2u) {
        float t = max(v_params.x, min(sz.y, 1.25));
        float dist = abs(p.y - sz.y * 0.5);
        cov = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dist);
    } else if (v_kind == 3u) {
        float t = max(v_params.x, 1.0);
        float y1 = min(t * 0.5 + 0.15, sz.y * 0.25);
        float y2 = max(sz.y - t * 0.5 - 0.15, sz.y * 0.75);
        float dist = min(abs(p.y - y1), abs(p.y - y2));
        cov = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dist);
    } else if (v_kind == 4u) {
        float t = max(v_params.x, 1.15);
        float wavelength = max(v_params.y, 6.0);
        float amp = max((sz.y - t) * 0.45, 0.75);
        float freq = 6.28318530718 / wavelength;
        float phase = p.x * freq;
        float wave_y = sz.y * 0.5 + sin(phase) * amp;
        float slope = cos(phase) * amp * freq;
        float dist = abs(p.y - wave_y) / sqrt(1.0 + slope * slope);
        cov = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dist);
    } else if (v_kind == 5u) {
        float t = max(v_params.x, 1.4);
        float period = max(v_params.y, 3.0);
        float cell_x = mod(p.x, period) - period * 0.5;
        float cell_y = p.y - sz.y * 0.5;
        float dist = length(vec2(cell_x, cell_y));
        float r = min(t * 0.55, period * 0.35);
        cov = 1.0 - smoothstep(r - aa, r + aa, dist);
    } else if (v_kind == 6u) {
        float t = max(v_params.x, 1.25);
        float period = max(v_params.y, 6.0);
        float duty = (v_params.z > 0.0) ? clamp(v_params.z, 0.15, 0.9) : 0.58;
        float dash_len = period * duty;
        float cell_x = mod(p.x, period);
        float dx = max(0.0, cell_x - dash_len);
        float dy = abs(p.y - sz.y * 0.5);
        float cov_x = 1.0 - smoothstep(0.0, aa, dx);
        float cov_y = 1.0 - smoothstep(t * 0.5 - aa, t * 0.5 + aa, dy);
        cov = cov_x * cov_y;
    } else if (v_kind == 7u) {
        vec2 half_sz = sz * 0.5;
        float max_r = min(half_sz.x, half_sz.y);
        float r = (v_params.x > 0.0) ? min(v_params.x, max_r) : max_r;
        float sdf = rounded_box_sdf(p - half_sz, half_sz, r);
        cov = 1.0 - smoothstep(-aa, aa, sdf);
    }

    float alpha = v_color.a * cov;
    if (alpha <= 0.001) discard;
    frag_color = vec4(v_color.rgb, alpha);
}
`;

/** GLSL ES 3.00 vertex shader for Pass 2 (instanced glyph atlas quads, supporting Color Emoji). */
export const GLYPH_VERT_GLES3 = `#version 300 es
precision highp float;

uniform vec4 u_viewport;

layout(location = 0) in vec4 a_rect;
layout(location = 1) in vec4 a_uv_rect;
layout(location = 2) in vec4 a_color;
layout(location = 3) in float a_is_color;

out vec2 v_uv;
out vec4 v_color;
flat out float v_is_color;

vec2 unit_quad(int idx) {
    if (idx == 0) return vec2(0.0, 0.0);
    if (idx == 1) return vec2(1.0, 0.0);
    if (idx == 2) return vec2(0.0, 1.0);
    if (idx == 3) return vec2(0.0, 1.0);
    if (idx == 4) return vec2(1.0, 0.0);
    return vec2(1.0, 1.0);
}

void main() {
    vec2 unit = unit_quad(gl_VertexID);
    vec2 pos = a_rect.xy + unit * a_rect.zw;
    vec2 inv_size = vec2(1.0 / max(u_viewport.x, 1.0), 1.0 / max(u_viewport.y, 1.0));
    vec2 ndc = vec2(
        pos.x * inv_size.x * 2.0 - 1.0,
        1.0 - pos.y * inv_size.y * 2.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_uv = mix(a_uv_rect.xy, a_uv_rect.zw, unit);
    v_color = a_color;
    v_is_color = a_is_color;
}
`;

/** GLSL ES 3.00 fragment shader for Pass 2 (alpha-tinted text + untinted RGBA Color Emoji). */
export const GLYPH_FRAG_GLES3 = `#version 300 es
precision highp float;

uniform sampler2D u_atlas;

in vec2 v_uv;
in vec4 v_color;
flat in float v_is_color;

out vec4 frag_color;

void main() {
    vec4 tex = texture(u_atlas, v_uv);
    float alpha = v_color.a * tex.a;
    if (alpha <= 0.001) discard;
    vec3 rgb = (v_is_color > 0.5) ? tex.rgb : v_color.rgb;
    frag_color = vec4(rgb, alpha);
}
`;

/** GLSL ES 3.00 vertex shader for Pass 3 (Kitty Graphics inline images). */
export const IMAGE_VERT_GLES3 = `#version 300 es
precision highp float;

uniform vec4 u_viewport;

layout(location = 0) in vec4 a_rect;
layout(location = 1) in vec4 a_uv_rect;

out vec2 v_uv;

vec2 unit_quad(int idx) {
    if (idx == 0) return vec2(0.0, 0.0);
    if (idx == 1) return vec2(1.0, 0.0);
    if (idx == 2) return vec2(0.0, 1.0);
    if (idx == 3) return vec2(0.0, 1.0);
    if (idx == 4) return vec2(1.0, 0.0);
    return vec2(1.0, 1.0);
}

void main() {
    vec2 unit = unit_quad(gl_VertexID);
    vec2 pos = a_rect.xy + unit * a_rect.zw;
    vec2 inv_size = vec2(1.0 / max(u_viewport.x, 1.0), 1.0 / max(u_viewport.y, 1.0));
    vec2 ndc = vec2(
        pos.x * inv_size.x * 2.0 - 1.0,
        1.0 - pos.y * inv_size.y * 2.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_uv = mix(a_uv_rect.xy, a_uv_rect.zw, unit);
}
`;

/** GLSL ES 3.00 fragment shader for Pass 3 (Kitty Graphics inline RGBA textures). */
export const IMAGE_FRAG_GLES3 = `#version 300 es
precision highp float;

uniform sampler2D u_image;

in vec2 v_uv;

out vec4 frag_color;

void main() {
    vec4 tex = texture(u_image, v_uv);
    if (tex.a <= 0.001) discard;
    frag_color = tex;
}
`;

/** Minimal duck-typed offscreen 2D canvas context interface for WebGL 2 glyph atlas rasterization. */
export interface Canvas2DContextLike {
  font: string;
  fillStyle: string;
  textAlign: string;
  textBaseline: string;
  clearRect(x: number, y: number, w: number, h: number): void;
  fillText(text: string, x: number, y: number): void;
  getImageData?(
    sx: number,
    sy: number,
    sw: number,
    sh: number,
  ): { data: Uint8ClampedArray | Uint8Array; width: number; height: number };
}

/** Minimal duck-typed offscreen 2D canvas interface (`OffscreenCanvas`, `wx.createOffscreenCanvas`, etc.). */
export interface Offscreen2DCanvasLike {
  width: number;
  height: number;
  getContext(type: "2d"): Canvas2DContextLike | null;
}

/** Factory creating a 2D offscreen canvas of `(width, height)` pixels for WebGL 2 glyph atlas rasterization. */
export type Offscreen2DCanvasFactory = (width: number, height: number) => Offscreen2DCanvasLike;

/** Minimal duck-typed WebGL 2 context interface (zero DOM lib dependency). */
export interface WebGL2ContextLike {
  readonly VERTEX_SHADER: number;
  readonly FRAGMENT_SHADER: number;
  readonly COMPILE_STATUS: number;
  readonly LINK_STATUS: number;
  readonly ARRAY_BUFFER: number;
  readonly STREAM_DRAW: number;
  readonly FLOAT: number;
  readonly UNSIGNED_INT: number;
  readonly UNSIGNED_BYTE: number;
  readonly TRIANGLES: number;
  readonly BLEND: number;
  readonly SRC_ALPHA: number;
  readonly ONE_MINUS_SRC_ALPHA: number;
  readonly ONE: number;
  readonly COLOR_BUFFER_BIT: number;
  readonly TEXTURE_2D: number;
  readonly TEXTURE0: number;
  readonly RGBA: number;
  readonly TEXTURE_MIN_FILTER: number;
  readonly TEXTURE_MAG_FILTER: number;
  readonly TEXTURE_WRAP_S: number;
  readonly TEXTURE_WRAP_T: number;
  readonly LINEAR: number;
  readonly CLAMP_TO_EDGE: number;
  readonly UNPACK_ALIGNMENT: number;

  createShader(type: number): unknown;
  shaderSource(shader: unknown, source: string): void;
  compileShader(shader: unknown): void;
  getShaderParameter(shader: unknown, pname: number): unknown;
  getShaderInfoLog(shader: unknown): string | null;
  deleteShader(shader: unknown): void;

  createProgram(): unknown;
  attachShader(program: unknown, shader: unknown): void;
  linkProgram(program: unknown): void;
  getProgramParameter(program: unknown, pname: number): unknown;
  getProgramInfoLog(program: unknown): string | null;
  useProgram(program: unknown): void;
  deleteProgram(program: unknown): void;

  getUniformLocation(program: unknown, name: string): unknown;
  uniform4f(location: unknown, x: number, y: number, z: number, w: number): void;
  uniform1i(location: unknown, x: number): void;

  createVertexArray(): unknown;
  bindVertexArray(vao: unknown): void;
  deleteVertexArray(vao: unknown): void;

  createBuffer(): unknown;
  bindBuffer(target: number, buffer: unknown): void;
  bufferData(target: number, data: ArrayBufferView | number, usage: number): void;
  bufferSubData(target: number, dstByteOffset: number, srcData: ArrayBufferView): void;
  deleteBuffer(buffer: unknown): void;

  enableVertexAttribArray(index: number): void;
  vertexAttribPointer(
    index: number,
    size: number,
    type: number,
    normalized: boolean,
    stride: number,
    offset: number,
  ): void;
  vertexAttribIPointer(
    index: number,
    size: number,
    type: number,
    stride: number,
    offset: number,
  ): void;
  vertexAttribDivisor(index: number, divisor: number): void;

  createTexture(): unknown;
  activeTexture(texture: number): void;
  bindTexture(target: number, texture: unknown): void;
  texParameteri(target: number, pname: number, param: number): void;
  pixelStorei(pname: number, param: number): void;
  texImage2D(
    target: number,
    level: number,
    internalformat: number,
    width: number,
    height: number,
    border: number,
    format: number,
    type: number,
    pixels: ArrayBufferView | null,
  ): void;
  texSubImage2D(
    target: number,
    level: number,
    xoffset: number,
    yoffset: number,
    width: number,
    height: number,
    format: number,
    type: number,
    pixels: ArrayBufferView,
  ): void;
  deleteTexture(texture: unknown): void;

  viewport(x: number, y: number, width: number, height: number): void;
  enable(cap: number): void;
  blendFuncSeparate(srcRGB: number, dstRGB: number, srcAlpha: number, dstAlpha: number): void;
  clearColor(r: number, g: number, b: number, a: number): void;
  clear(mask: number): void;
  drawArraysInstanced(mode: number, first: number, count: number, instanceCount: number): void;
}

/** Configuration options for {@link WebGL2TerminalRenderer}. */
export interface WebGL2TerminalOptions {
  /** Monospace font family used when rasterizing glyphs into the atlas. */
  fontFamily?: string;
  /** Device pixel ratio (`1..4`, default `1`). */
  devicePixelRatio?: number;
  /** Initial glyph atlas square dimension in pixels (default `1024`). */
  atlasSize?: number;
  /**
   * Factory returning an offscreen 2D canvas for glyph rasterization.
   *
   * - Browser: `(w, h) => new OffscreenCanvas(w, h)` (used automatically if `OffscreenCanvas` exists)
   * - WeChat Mini-Program: `(w, h) => wx.createOffscreenCanvas({ type: "2d", width: w, height: h })`
   * - Alipay Mini-Program: `(w, h) => my.createOffscreenCanvas(w, h)`
   */
  createOffscreenCanvas?: Offscreen2DCanvasFactory;
}

/** Telemetry returned by {@link WebGL2TerminalRenderer.renderScene}. */
export interface WebGL2RenderStats {
  quadCount: number;
  glyphCount: number;
  imageCount: number;
  drawCalls: number;
  atlasGlyphsCached: number;
}

interface AtlasEntry {
  u0: number;
  v0: number;
  u1: number;
  v1: number;
  widthPx: number;
  heightPx: number;
  isColor: boolean;
}

interface CachedWebGL2Image {
  texture: unknown;
  lastUsedFrame: number;
}

const GLYPH_FLOATS_PER_INSTANCE = 13; // rect(4) + uv(4) + color(4) + isColor(1)
const IMAGE_FLOATS_PER_INSTANCE = 8; // rect(4) + uv(4)
const MAX_CACHED_IMAGES = 128;

/**
 * Shelf-packed WebGL 2 glyph texture atlas rasterizing glyphs (including full-color RGBA emoji)
 * onto a reusable 2D scratch canvas and uploading only newly rasterized glyphs via `texSubImage2D`.
 */
class WebGL2GlyphAtlas {
  readonly size: number;
  private readonly gl: WebGL2ContextLike;
  readonly texture: unknown;
  private readonly scratchCanvas: Offscreen2DCanvasLike | null;
  private readonly scratchCtx: Canvas2DContextLike | null;
  private readonly entries = new Map<string, AtlasEntry>();
  private cursorX = 1;
  private cursorY = 1;
  private shelfHeight = 0;

  constructor(
    gl: WebGL2ContextLike,
    size: number,
    createOffscreenCanvas?: Offscreen2DCanvasFactory,
  ) {
    this.gl = gl;
    this.size = Math.max(256, Math.min(4096, size));

    this.texture = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.texImage2D(
      gl.TEXTURE_2D,
      0,
      gl.RGBA,
      this.size,
      this.size,
      0,
      gl.RGBA,
      gl.UNSIGNED_BYTE,
      new Uint8Array(this.size * this.size * 4),
    );

    const factory = createOffscreenCanvas ?? defaultOffscreenFactory();
    if (factory) {
      const canvas = factory(128, 128);
      this.scratchCanvas = canvas;
      this.scratchCtx = canvas.getContext("2d");
    } else {
      this.scratchCanvas = null;
      this.scratchCtx = null;
    }
  }

  get cachedCount(): number {
    return this.entries.size;
  }

  getOrRasterize(
    ch: string,
    bold: boolean,
    italic: boolean,
    fontPx: number,
    cellW: number,
    cellH: number,
    fontFamily: string,
  ): AtlasEntry | null {
    const qFont = Math.round(fontPx * 2);
    const isColor = isEmojiChar(ch);
    const key = `${ch}|${bold ? 1 : 0}|${italic ? 1 : 0}|${qFont}`;
    const existing = this.entries.get(key);
    if (existing) return existing;

    const wide = isWideChar(ch);
    const w = Math.max(4, Math.min(128, Math.ceil((wide ? cellW * 2 : cellW) + 2)));
    const h = Math.max(4, Math.min(128, Math.ceil(cellH + 2)));

    if (this.cursorX + w + 1 > this.size) {
      this.cursorX = 1;
      this.cursorY += this.shelfHeight + 1;
      this.shelfHeight = 0;
    }
    if (this.cursorY + h + 1 > this.size) {
      this.entries.clear();
      this.cursorX = 1;
      this.cursorY = 1;
      this.shelfHeight = 0;
    }

    const dstX = this.cursorX;
    const dstY = this.cursorY;
    this.cursorX += w + 1;
    if (h > this.shelfHeight) this.shelfHeight = h;

    const rgba = this.rasterizeCell(ch, bold, italic, isColor, fontPx, w, h, fontFamily);
    this.gl.bindTexture(this.gl.TEXTURE_2D, this.texture);
    this.gl.texSubImage2D(
      this.gl.TEXTURE_2D,
      0,
      dstX,
      dstY,
      w,
      h,
      this.gl.RGBA,
      this.gl.UNSIGNED_BYTE,
      rgba,
    );

    const inv = 1 / this.size;
    const entry: AtlasEntry = {
      u0: dstX * inv,
      v0: dstY * inv,
      u1: (dstX + w) * inv,
      v1: (dstY + h) * inv,
      widthPx: w,
      heightPx: h,
      isColor,
    };
    this.entries.set(key, entry);
    return entry;
  }

  private rasterizeCell(
    ch: string,
    bold: boolean,
    italic: boolean,
    isColor: boolean,
    fontPx: number,
    w: number,
    h: number,
    fontFamily: string,
  ): Uint8Array {
    const ctx = this.scratchCtx;
    if (this.scratchCanvas && ctx && typeof ctx.getImageData === "function") {
      if (this.scratchCanvas.width < w) this.scratchCanvas.width = w;
      if (this.scratchCanvas.height < h) this.scratchCanvas.height = h;
      ctx.clearRect(0, 0, w, h);
      ctx.fillStyle = "#ffffff";
      ctx.textAlign = "left";
      ctx.textBaseline = "middle";
      const weight = bold && !isColor ? "bold " : "";
      const slant = italic && !isColor ? "italic " : "";
      const family = isColor
        ? `"Apple Color Emoji", "Segoe UI Emoji", "Noto Color Emoji", ${fontFamily}`
        : fontFamily;
      ctx.font = `${slant}${weight}${fontPx}px ${family}`;
      ctx.fillText(ch, 1, h * 0.52);
      const img = ctx.getImageData(0, 0, w, h);
      return img.data instanceof Uint8Array
        ? img.data
        : new Uint8Array(img.data.buffer, img.data.byteOffset, img.data.byteLength);
    }

    // Minimal deterministic fallback if host provided no 2D offscreen canvas
    const out = new Uint8Array(w * h * 4);
    const padX = Math.max(1, Math.floor(w * 0.18));
    const padY = Math.max(1, Math.floor(h * 0.2));
    for (let y = padY; y < h - padY; y++) {
      for (let x = padX; x < w - padX; x++) {
        const edge = x === padX || x === w - padX - 1 || y === padY || y === h - padY - 1;
        if (isColor || edge) {
          const i = (y * w + x) * 4;
          out[i] = 255;
          out[i + 1] = isColor ? 185 : 255;
          out[i + 2] = isColor ? 48 : 255;
          out[i + 3] = 255;
        }
      }
    }
    return out;
  }

  dispose(): void {
    this.gl.deleteTexture(this.texture);
    this.entries.clear();
  }
}

/**
 * Hardware-accelerated WebGL 2 terminal renderer executing:
 * - Pass 1 (instanced quads + analytic underlines)
 * - Pass 2 (instanced dual-mode text + RGBA Color Emoji glyphs)
 * - Pass 3 (Kitty Graphics inline RGBA images across all 3 Z-layers)
 */
export class WebGL2TerminalRenderer {
  private readonly gl: WebGL2ContextLike;
  private readonly fontFamily: string;
  private devicePixelRatio: number;

  private readonly quadProgram: unknown;
  private readonly quadViewportLoc: unknown;
  private readonly quadVao: unknown;
  private readonly quadVbo: unknown;
  private quadVboBytes = 0;

  private readonly glyphProgram: unknown;
  private readonly glyphViewportLoc: unknown;
  private readonly glyphAtlasLoc: unknown;
  private readonly glyphVao: unknown;
  private readonly glyphVbo: unknown;
  private glyphVboBytes = 0;
  private glyphFloatBuf = new Float32Array(1024 * GLYPH_FLOATS_PER_INSTANCE);

  private readonly imageProgram: unknown;
  private readonly imageViewportLoc: unknown;
  private readonly imageTexLoc: unknown;
  private readonly imageVao: unknown;
  private readonly imageVbo: unknown;
  private imageVboBytes = 0;
  private imageFloatBuf = new Float32Array(32 * IMAGE_FLOATS_PER_INSTANCE);
  private readonly imageCache = new Map<string, CachedWebGL2Image>();
  private frameCounter = 0;

  private readonly atlas: WebGL2GlyphAtlas;

  constructor(gl: WebGL2ContextLike, options: WebGL2TerminalOptions = {}) {
    this.gl = gl;
    this.fontFamily = options.fontFamily ?? "ui-monospace, SFMono-Regular, Menlo, monospace";
    this.devicePixelRatio = Math.max(0.5, Math.min(4, options.devicePixelRatio ?? 1));

    // Pass 1: Instanced Quads
    this.quadProgram = compileProgram(gl, QUAD_VERT_GLES3, QUAD_FRAG_GLES3);
    this.quadViewportLoc = gl.getUniformLocation(this.quadProgram, "u_viewport");
    this.quadVao = gl.createVertexArray();
    this.quadVbo = gl.createBuffer();

    gl.bindVertexArray(this.quadVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.quadVbo);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 4, gl.FLOAT, false, GPU_QUAD_STRIDE_BYTES, 0);
    gl.vertexAttribDivisor(0, 1);

    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 4, gl.FLOAT, false, GPU_QUAD_STRIDE_BYTES, 16);
    gl.vertexAttribDivisor(1, 1);

    gl.enableVertexAttribArray(2);
    gl.vertexAttribIPointer(2, 1, gl.UNSIGNED_INT, GPU_QUAD_STRIDE_BYTES, 32);
    gl.vertexAttribDivisor(2, 1);

    gl.enableVertexAttribArray(3);
    gl.vertexAttribPointer(3, 3, gl.FLOAT, false, GPU_QUAD_STRIDE_BYTES, 36);
    gl.vertexAttribDivisor(3, 1);
    gl.bindVertexArray(null);

    // Pass 2: Instanced Glyphs (alpha-tinted text + untinted Color Emoji)
    this.glyphProgram = compileProgram(gl, GLYPH_VERT_GLES3, GLYPH_FRAG_GLES3);
    this.glyphViewportLoc = gl.getUniformLocation(this.glyphProgram, "u_viewport");
    this.glyphAtlasLoc = gl.getUniformLocation(this.glyphProgram, "u_atlas");
    this.glyphVao = gl.createVertexArray();
    this.glyphVbo = gl.createBuffer();

    const glyphStride = GLYPH_FLOATS_PER_INSTANCE * 4; // 52 bytes
    gl.bindVertexArray(this.glyphVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.glyphVbo);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 4, gl.FLOAT, false, glyphStride, 0);
    gl.vertexAttribDivisor(0, 1);

    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 4, gl.FLOAT, false, glyphStride, 16);
    gl.vertexAttribDivisor(1, 1);

    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 4, gl.FLOAT, false, glyphStride, 32);
    gl.vertexAttribDivisor(2, 1);

    gl.enableVertexAttribArray(3);
    gl.vertexAttribPointer(3, 1, gl.FLOAT, false, glyphStride, 48);
    gl.vertexAttribDivisor(3, 1);
    gl.bindVertexArray(null);

    // Pass 3: Kitty Graphics Inline Images
    this.imageProgram = compileProgram(gl, IMAGE_VERT_GLES3, IMAGE_FRAG_GLES3);
    this.imageViewportLoc = gl.getUniformLocation(this.imageProgram, "u_viewport");
    this.imageTexLoc = gl.getUniformLocation(this.imageProgram, "u_image");
    this.imageVao = gl.createVertexArray();
    this.imageVbo = gl.createBuffer();

    const imageStride = IMAGE_FLOATS_PER_INSTANCE * 4; // 32 bytes
    gl.bindVertexArray(this.imageVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.imageVbo);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 4, gl.FLOAT, false, imageStride, 0);
    gl.vertexAttribDivisor(0, 1);

    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 4, gl.FLOAT, false, imageStride, 16);
    gl.vertexAttribDivisor(1, 1);
    gl.bindVertexArray(null);

    this.atlas = new WebGL2GlyphAtlas(
      gl,
      options.atlasSize ?? 1024,
      options.createOffscreenCanvas,
    );
  }

  /** Update the logical-to-physical display scale factor (e.g. `wx.getWindowInfo().pixelRatio`). */
  setDevicePixelRatio(dpr: number): void {
    this.devicePixelRatio = Math.max(0.5, Math.min(4, dpr));
  }

  /** Decode and render a binary `GHFR` v2 packet in one step. */
  renderPacket(packetBytes: Uint8Array): WebGL2RenderStats {
    const scene = decodeGpuFramePacket(packetBytes);
    return this.renderScene(scene);
  }

  /** Render a {@link DecodedGpuScene} across all 3 Z-ordered passes. */
  renderScene(scene: DecodedGpuScene): WebGL2RenderStats {
    const gl = this.gl;
    const dpr = this.devicePixelRatio;
    const logicalW = Math.max(1, scene.width);
    const logicalH = Math.max(1, scene.height);
    const physW = Math.max(1, Math.round(logicalW * dpr));
    const physH = Math.max(1, Math.round(logicalH * dpr));
    this.frameCounter += 1;

    // Upload any new Kitty Graphics textures into GPU cache
    if (scene.imageTextures.length > 0) {
      this.syncImageTextures(scene);
    }

    gl.viewport(0, 0, physW, physH);
    gl.enable(gl.BLEND);
    gl.blendFuncSeparate(
      gl.SRC_ALPHA,
      gl.ONE_MINUS_SRC_ALPHA,
      gl.ONE,
      gl.ONE_MINUS_SRC_ALPHA,
    );
    gl.clearColor(
      scene.clearColor[0],
      scene.clearColor[1],
      scene.clearColor[2],
      scene.clearColor[3],
    );
    gl.clear(gl.COLOR_BUFFER_BIT);

    let drawCalls = 0;

    // Pass 3a: Kitty Graphics images below cell backgrounds
    drawCalls += this.renderImageLayer(
      IMAGE_LAYER.BELOW_BACKGROUND,
      scene,
      logicalW,
      logicalH,
      dpr,
    );

    // Pass 1: Zero-copy packed QuadInstance upload & instanced draw
    if (scene.quadCount > 0) {
      gl.useProgram(this.quadProgram);
      gl.uniform4f(this.quadViewportLoc, logicalW, logicalH, dpr, 0);
      gl.bindVertexArray(this.quadVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.quadVbo);

      if (scene.quadBytes.byteLength > this.quadVboBytes) {
        this.quadVboBytes = nextPow2(scene.quadBytes.byteLength);
        gl.bufferData(gl.ARRAY_BUFFER, this.quadVboBytes, gl.STREAM_DRAW);
      }
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, scene.quadBytes);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, scene.quadCount);
      drawCalls += 1;
    }

    // Pass 3b: Kitty Graphics images above backgrounds and below text
    drawCalls += this.renderImageLayer(IMAGE_LAYER.BELOW_TEXT, scene, logicalW, logicalH, dpr);

    // Pass 2: Build glyph instances (text + Color Emoji) & draw from shelf-packed atlas
    const fontPx = Math.max(8, Math.min(96, scene.lineHeight * 0.74)) * dpr;
    const cellWPx = scene.cellWidth * dpr;
    const cellHPx = scene.lineHeight * dpr;
    const invDpr = 1 / dpr;

    let glyphCount = 0;
    for (let r = 0; r < scene.glyphRuns.length; r++) {
      const run = scene.glyphRuns[r];
      const bold = (run.flags & GLYPH_FLAG.BOLD) !== 0;
      const italic = (run.flags & GLYPH_FLAG.ITALIC) !== 0;
      const faint = (run.flags & GLYPH_FLAG.FAINT) !== 0;
      const alpha = faint ? run.color[3] * 0.55 : run.color[3];

      let cellCol = 0;
      for (const ch of run.text) {
        const advanceCells = isWideChar(ch) ? 2 : 1;
        if (ch !== " " && ch !== "\t") {
          const entry = this.atlas.getOrRasterize(
            ch,
            bold,
            italic,
            fontPx,
            cellWPx,
            cellHPx,
            this.fontFamily,
          );
          if (entry) {
            const neededFloats = (glyphCount + 1) * GLYPH_FLOATS_PER_INSTANCE;
            if (neededFloats > this.glyphFloatBuf.length) {
              const next = new Float32Array(this.glyphFloatBuf.length * 2);
              next.set(this.glyphFloatBuf);
              this.glyphFloatBuf = next;
            }
            const base = glyphCount * GLYPH_FLOATS_PER_INSTANCE;
            this.glyphFloatBuf[base] = run.x + cellCol * scene.cellWidth - invDpr;
            this.glyphFloatBuf[base + 1] = run.y - invDpr;
            this.glyphFloatBuf[base + 2] = entry.widthPx * invDpr;
            this.glyphFloatBuf[base + 3] = entry.heightPx * invDpr;

            this.glyphFloatBuf[base + 4] = entry.u0;
            this.glyphFloatBuf[base + 5] = entry.v0;
            this.glyphFloatBuf[base + 6] = entry.u1;
            this.glyphFloatBuf[base + 7] = entry.v1;

            this.glyphFloatBuf[base + 8] = run.color[0];
            this.glyphFloatBuf[base + 9] = run.color[1];
            this.glyphFloatBuf[base + 10] = run.color[2];
            this.glyphFloatBuf[base + 11] = alpha;
            this.glyphFloatBuf[base + 12] = entry.isColor ? 1.0 : 0.0;
            glyphCount += 1;
          }
        }
        cellCol += advanceCells;
      }
    }

    if (glyphCount > 0) {
      const uploadView = this.glyphFloatBuf.subarray(0, glyphCount * GLYPH_FLOATS_PER_INSTANCE);
      gl.useProgram(this.glyphProgram);
      gl.uniform4f(this.glyphViewportLoc, logicalW, logicalH, dpr, 0);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.atlas.texture);
      gl.uniform1i(this.glyphAtlasLoc, 0);

      gl.bindVertexArray(this.glyphVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glyphVbo);
      if (uploadView.byteLength > this.glyphVboBytes) {
        this.glyphVboBytes = nextPow2(uploadView.byteLength);
        gl.bufferData(gl.ARRAY_BUFFER, this.glyphVboBytes, gl.STREAM_DRAW);
      }
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, uploadView);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, glyphCount);
      drawCalls += 1;
    }

    // Pass 3c: Kitty Graphics images above terminal text
    drawCalls += this.renderImageLayer(IMAGE_LAYER.ABOVE_TEXT, scene, logicalW, logicalH, dpr);

    gl.bindVertexArray(null);

    return {
      quadCount: scene.quadCount,
      glyphCount,
      imageCount: scene.images.length,
      drawCalls,
      atlasGlyphsCached: this.atlas.cachedCount,
    };
  }

  private syncImageTextures(scene: DecodedGpuScene): void {
    const gl = this.gl;
    for (let i = 0; i < scene.imageTextures.length; i++) {
      const tex = scene.imageTextures[i];
      const key = `${tex.id}:${tex.generation}`;
      const existing = this.imageCache.get(key);
      if (existing) {
        existing.lastUsedFrame = this.frameCounter;
        continue;
      }

      if (this.imageCache.size >= MAX_CACHED_IMAGES) {
        let oldestKey: string | null = null;
        let oldestFrame = Infinity;
        for (const [k, entry] of this.imageCache.entries()) {
          if (entry.lastUsedFrame < oldestFrame) {
            oldestFrame = entry.lastUsedFrame;
            oldestKey = k;
          }
        }
        if (oldestKey !== null) {
          const evicted = this.imageCache.get(oldestKey);
          if (evicted) gl.deleteTexture(evicted.texture);
          this.imageCache.delete(oldestKey);
        }
      }

      const handle = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, handle);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
      gl.texImage2D(
        gl.TEXTURE_2D,
        0,
        gl.RGBA,
        tex.width,
        tex.height,
        0,
        gl.RGBA,
        gl.UNSIGNED_BYTE,
        tex.rgba,
      );
      this.imageCache.set(key, { texture: handle, lastUsedFrame: this.frameCounter });
    }
  }

  private renderImageLayer(
    layer: GpuImageLayer,
    scene: DecodedGpuScene,
    logicalW: number,
    logicalH: number,
    dpr: number,
  ): number {
    if (scene.images.length === 0) return 0;
    const gl = this.gl;
    let draws = 0;

    for (let i = 0; i < scene.images.length; i++) {
      const p = scene.images[i];
      if (p.layer !== layer) continue;
      const key = `${p.imageId}:${p.imageGeneration}`;
      const cached = this.imageCache.get(key);
      if (!cached) continue;
      cached.lastUsedFrame = this.frameCounter;

      this.imageFloatBuf[0] = p.rect[0];
      this.imageFloatBuf[1] = p.rect[1];
      this.imageFloatBuf[2] = p.rect[2];
      this.imageFloatBuf[3] = p.rect[3];
      this.imageFloatBuf[4] = p.uvRect[0];
      this.imageFloatBuf[5] = p.uvRect[1];
      this.imageFloatBuf[6] = p.uvRect[2];
      this.imageFloatBuf[7] = p.uvRect[3];

      const view = this.imageFloatBuf.subarray(0, IMAGE_FLOATS_PER_INSTANCE);
      gl.useProgram(this.imageProgram);
      gl.uniform4f(this.imageViewportLoc, logicalW, logicalH, dpr, 0);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, cached.texture);
      gl.uniform1i(this.imageTexLoc, 0);

      gl.bindVertexArray(this.imageVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.imageVbo);
      if (view.byteLength > this.imageVboBytes) {
        this.imageVboBytes = nextPow2(view.byteLength);
        gl.bufferData(gl.ARRAY_BUFFER, this.imageVboBytes, gl.STREAM_DRAW);
      }
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, view);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, 1);
      draws += 1;
    }

    return draws;
  }

  /** Release all GPU programs, buffers, vertex arrays, cached Kitty textures, and glyph atlas. */
  dispose(): void {
    const gl = this.gl;
    this.atlas.dispose();
    for (const entry of this.imageCache.values()) {
      gl.deleteTexture(entry.texture);
    }
    this.imageCache.clear();
    gl.deleteBuffer(this.quadVbo);
    gl.deleteVertexArray(this.quadVao);
    gl.deleteProgram(this.quadProgram);
    gl.deleteBuffer(this.glyphVbo);
    gl.deleteVertexArray(this.glyphVao);
    gl.deleteProgram(this.glyphProgram);
    gl.deleteBuffer(this.imageVbo);
    gl.deleteVertexArray(this.imageVao);
    gl.deleteProgram(this.imageProgram);
  }
}

function compileProgram(
  gl: WebGL2ContextLike,
  vertSrc: string,
  fragSrc: string,
): unknown {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vertSrc);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fragSrc);
  const prog = gl.createProgram();
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  const ok = gl.getProgramParameter(prog, gl.LINK_STATUS);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!ok) {
    const log = gl.getProgramInfoLog(prog) ?? "unknown link error";
    gl.deleteProgram(prog);
    throw new Error(`WebGL2 program link failed: ${log}`);
  }
  return prog;
}

function compileShader(gl: WebGL2ContextLike, type: number, source: string): unknown {
  const shader = gl.createShader(type);
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  const ok = gl.getShaderParameter(shader, gl.COMPILE_STATUS);
  if (!ok) {
    const log = gl.getShaderInfoLog(shader) ?? "unknown compile error";
    gl.deleteShader(shader);
    throw new Error(`WebGL2 shader compile failed: ${log}`);
  }
  return shader;
}

function nextPow2(v: number): number {
  let n = 64;
  while (n < v) n *= 2;
  return n;
}

function defaultOffscreenFactory(): Offscreen2DCanvasFactory | null {
  const g = globalThis as {
    OffscreenCanvas?: new (w: number, h: number) => Offscreen2DCanvasLike;
  };
  if (typeof g.OffscreenCanvas === "function") {
    const Ctor = g.OffscreenCanvas;
    return (w, h) => new Ctor(w, h);
  }
  return null;
}

/** Returns `true` when `ch` belongs to a Unicode Color Emoji block. */
export function isEmojiChar(ch: string): boolean {
  const cp = ch.codePointAt(0);
  if (cp === undefined) return false;
  return (
    (cp >= 0x231a && cp <= 0x231b) ||
    (cp >= 0x23e9 && cp <= 0x23f3) ||
    (cp >= 0x23f8 && cp <= 0x23fa) ||
    (cp >= 0x2600 && cp <= 0x27bf) ||
    (cp >= 0x2934 && cp <= 0x2935) ||
    (cp >= 0x2b05 && cp <= 0x2b07) ||
    (cp >= 0x2b1b && cp <= 0x2b1c) ||
    cp === 0x2b50 ||
    cp === 0x2b55 ||
    cp === 0x1f004 ||
    cp === 0x1f0cf ||
    (cp >= 0x1f170 && cp <= 0x1f251) ||
    (cp >= 0x1f300 && cp <= 0x1faff)
  );
}

/**
 * East Asian Wide / Emoji width check matching standard terminal 2-column rules
 * with zero external dependencies.
 */
export function isWideChar(ch: string): boolean {
  const cp = ch.codePointAt(0);
  if (cp === undefined || cp < 0x1100) return false;
  return (
    (cp >= 0x1100 && cp <= 0x115f) ||
    cp === 0x2329 ||
    cp === 0x232a ||
    (cp >= 0x2e80 && cp <= 0x303e) ||
    (cp >= 0x3040 && cp <= 0xa4cf) ||
    (cp >= 0xac00 && cp <= 0xd7a3) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0xfe10 && cp <= 0xfe19) ||
    (cp >= 0xfe30 && cp <= 0xfe6f) ||
    (cp >= 0xff00 && cp <= 0xff60) ||
    (cp >= 0xffe0 && cp <= 0xffe6) ||
    (cp >= 0x1f300 && cp <= 0x1faff) ||
    (cp >= 0x20000 && cp <= 0x3fffd)
  );
}
