/**
 * Zero-copy `DataView` decoder for binary `GHFR` v2 GPU frame packets emitted by
 * `native/src/gpu/packet.rs` (`GhosttySession.gpuPacket()`, `GhosttyTerminal.gpuPacket()`,
 * and the C-ABI `nsh_ghostty_surface_packet_encode`).
 *
 * Pure TypeScript — zero DOM/Window globals, runs identically in browsers,
 * QuickJS/NSH, and WeChat / Alipay / ByteDance Mini-Programs.
 */

/** Four-byte ASCII magic prefix (`"GHFR"`). */
export const GPU_PACKET_MAGIC = "GHFR" as const;

/** Binary `GHFR` v2 wire protocol version (supports Kitty Graphics images, ligatures & post-process). */
export const GPU_PACKET_VERSION = 2 as const;

/** Fixed byte length of the `GHFR` packet header. */
export const GPU_PACKET_HEADER_BYTES = 64 as const;

/** Fixed byte stride of one packed `QuadInstance` (48 bytes, matches GPU vertex layout). */
export const GPU_QUAD_STRIDE_BYTES = 48 as const;

/** Fixed byte header per serialized glyph run before its UTF-8 string bytes. */
export const GPU_GLYPH_RUN_HEADER_BYTES = 36 as const;

/** Fixed byte header per serialized Kitty Graphics image texture before its RGBA8 pixel bytes. */
export const GPU_IMAGE_TEXTURE_HEADER_BYTES = 24 as const;

/** Fixed byte length per serialized Kitty Graphics image placement (52 bytes). */
export const GPU_IMAGE_PLACEMENT_BYTES = 52 as const;

/** Header flag bitmask bits in `GHFR` v2 (bytes `6..8`). */
export const PACKET_FLAG = {
  /** OpenType programming ligatures enabled for text shaping. */
  LIGATURES: 1 << 0,
  /** Inline Kitty Graphics image section follows glyph runs. */
  HAS_IMAGES: 1 << 1,
  /** Custom WGSL post-process snippet follows image/glyph sections. */
  HAS_POST_PROCESS: 1 << 2,
} as const;

/** Z-order rendering layer discriminants for Kitty Graphics placements. */
export const IMAGE_LAYER = {
  /** Drawn beneath cell backgrounds (`z < i32::MIN / 2`). */
  BELOW_BACKGROUND: 0,
  /** Drawn above cell backgrounds and beneath terminal text (`i32::MIN / 2 <= z < 0`). */
  BELOW_TEXT: 1,
  /** Drawn above terminal text (`z >= 0`). */
  ABOVE_TEXT: 2,
} as const;

export type GpuImageLayer = (typeof IMAGE_LAYER)[keyof typeof IMAGE_LAYER];

/** Terminal renderer selection mode matching Rust `TerminalRendererMode`. */
export type TerminalRendererMode = "auto" | "gpu" | "canvas";

/** Discriminant constants for `GpuQuadInstance.kind`. */
export const QUAD_KIND = {
  SOLID_RECT: 0,
  HOLLOW_BORDER: 1,
  SINGLE_UNDERLINE: 2,
  DOUBLE_UNDERLINE: 3,
  CURLY_UNDERLINE: 4,
  DOTTED_UNDERLINE: 5,
  DASHED_UNDERLINE: 6,
  ROUNDED_PILL: 7,
} as const;

export type QuadKind = (typeof QUAD_KIND)[keyof typeof QUAD_KIND];

/** Bitmask constants for `GpuGlyphRun.flags`. */
export const GLYPH_FLAG = {
  BOLD: 1 << 0,
  ITALIC: 1 << 1,
  FAINT: 1 << 2,
  WIDE: 1 << 3,
  CURSOR_INVERTED: 1 << 4,
} as const;

/** Single instanced quad primitive decoded from a `GHFR` packet. */
export interface GpuQuadInstance {
  /** Logical bounds `[x, y, width, height]`. */
  rect: [number, number, number, number];
  /** Straight RGBA color in `0..1`. */
  color: [number, number, number, number];
  /** Quad rendering mode (`QUAD_KIND.*`). */
  kind: number;
  /** Kind-specific shader parameters (`[thickness, wavelengthOrPeriod, dutyOrRadius]`). */
  params: [number, number, number];
}

/** Single styled text run decoded from a `GHFR` packet. */
export interface GpuGlyphRun {
  /** Starting cell column (0-based). */
  col: number;
  /** Starting cell row (0-based). */
  row: number;
  /** Logical origin X in points. */
  x: number;
  /** Logical origin Y (row top) in points. */
  y: number;
  /** Straight RGBA foreground color in `0..1`. */
  color: [number, number, number, number];
  /** Style bitmask (`GLYPH_FLAG.*`). */
  flags: number;
  /** UTF-8 text run to render. */
  text: string;
}

/** Decoded straight-alpha RGBA8 texture referenced by inline Kitty Graphics placements. */
export interface GpuImageTexture {
  /** Unique image identifier matching `GpuImagePlacement.imageId`. */
  id: number;
  /** Monotonic generation stamp for GPU texture cache invalidation. */
  generation: number;
  /** Texture width in pixels. */
  width: number;
  /** Texture height in pixels. */
  height: number;
  /** Zero-copy view of `width * height * 4` straight-alpha RGBA8 pixels inside the packet. */
  rgba: Uint8Array;
}

/** Positioned inline Kitty Graphics image placement in logical terminal coordinates. */
export interface GpuImagePlacement {
  /** Image identifier matching `GpuImageTexture.id`. */
  imageId: number;
  /** Generation stamp matching `GpuImageTexture.generation`. */
  imageGeneration: number;
  /** Destination logical bounds `[x, y, width, height]` in points. */
  rect: [number, number, number, number];
  /** Normalized source crop UVs `[u0, v0, u1, v1]` in `0..1`. */
  uvRect: [number, number, number, number];
  /** Z-order rendering layer (`IMAGE_LAYER.*`). */
  layer: GpuImageLayer;
  /** Fine Z-index within `layer` (lower draws first). */
  zIndex: number;
}

/** Decoded GPU terminal scene ready for WebGL 2 or custom GPU renderers. */
export interface DecodedGpuScene {
  /** Monotonic frame revision counter. */
  revision: number;
  /** Terminal grid column count. */
  cols: number;
  /** Terminal grid row count. */
  rows: number;
  /** Logical surface width in points. */
  width: number;
  /** Logical surface height in points. */
  height: number;
  /** Monospace cell advance width in points. */
  cellWidth: number;
  /** Cell line height in points. */
  lineHeight: number;
  /** Inner surface padding in points. */
  padding: number;
  /** Background clear color `[r, g, b, a]` in `0..1`. */
  clearColor: [number, number, number, number];
  /** Number of packed quad instances. */
  quadCount: number;
  /**
   * Zero-copy view of the packed 48-byte `QuadInstance` GPU instance buffer inside the packet.
   * Can be uploaded directly to WebGL 2 `gl.bufferData(gl.ARRAY_BUFFER, scene.quadBytes, ...)`!
   */
  quadBytes: Uint8Array;
  /** Decoded JS quad objects (convenience view for inspection and tooling). */
  quads: GpuQuadInstance[];
  /** Decoded styled glyph runs. */
  glyphRuns: GpuGlyphRun[];
  /** Whether OpenType ligatures are enabled for this scene. */
  ligatures: boolean;
  /** Visible Kitty Graphics inline image placements sorted by `(layer, zIndex)`. */
  images: GpuImagePlacement[];
  /** Decoded RGBA8 textures referenced by `images`. */
  imageTextures: GpuImageTexture[];
  /** Optional custom WGSL post-process snippet (or `"crt"` preset) attached to this scene. */
  postProcessWgsl: string | null;
}

const MAX_IMAGE_RGBA_BYTES = 64 * 1024 * 1024;
const MAX_POST_PROCESS_WGSL_BYTES = 256 * 1024;

function readU64Le(view: DataView, offset: number): number {
  const lo = view.getUint32(offset, true);
  const hi = view.getUint32(offset + 4, true);
  return hi * 4294967296 + lo;
}

/**
 * Pure-JS UTF-8 decoder with zero reliance on global `TextDecoder` (some Mini-Program
 * JS engines lack `TextDecoder` or restrict encodings).
 */
function decodeUtf8(bytes: Uint8Array): string {
  if (typeof TextDecoder !== "undefined") {
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  }
  let out = "";
  let i = 0;
  const len = bytes.length;
  while (i < len) {
    const b0 = bytes[i++];
    if (b0 < 0x80) {
      out += String.fromCharCode(b0);
    } else if ((b0 & 0xe0) === 0xc0) {
      if (i >= len) throw new Error("Invalid UTF-8 (truncated 2-byte sequence)");
      const b1 = bytes[i++];
      if ((b1 & 0xc0) !== 0x80) throw new Error("Invalid UTF-8 continuation byte");
      const cp = ((b0 & 0x1f) << 6) | (b1 & 0x3f);
      if (cp < 0x80) throw new Error("Overlong UTF-8 2-byte sequence");
      out += String.fromCharCode(cp);
    } else if ((b0 & 0xf0) === 0xe0) {
      if (i + 1 >= len) throw new Error("Invalid UTF-8 (truncated 3-byte sequence)");
      const b1 = bytes[i++];
      const b2 = bytes[i++];
      if ((b1 & 0xc0) !== 0x80 || (b2 & 0xc0) !== 0x80) {
        throw new Error("Invalid UTF-8 continuation byte");
      }
      const cp = ((b0 & 0x0f) << 12) | ((b1 & 0x3f) << 6) | (b2 & 0x3f);
      if (cp < 0x800 || (cp >= 0xd800 && cp <= 0xdfff)) {
        throw new Error("Invalid UTF-8 3-byte codepoint");
      }
      out += String.fromCharCode(cp);
    } else if ((b0 & 0xf8) === 0xf0) {
      if (i + 2 >= len) throw new Error("Invalid UTF-8 (truncated 4-byte sequence)");
      const b1 = bytes[i++];
      const b2 = bytes[i++];
      const b3 = bytes[i++];
      if ((b1 & 0xc0) !== 0x80 || (b2 & 0xc0) !== 0x80 || (b3 & 0xc0) !== 0x80) {
        throw new Error("Invalid UTF-8 continuation byte");
      }
      const cp =
        ((b0 & 0x07) << 18) |
        ((b1 & 0x3f) << 12) |
        ((b2 & 0x3f) << 6) |
        (b3 & 0x3f);
      if (cp < 0x10000 || cp > 0x10ffff) {
        throw new Error("Invalid UTF-8 4-byte codepoint");
      }
      const adj = cp - 0x10000;
      out += String.fromCharCode(0xd800 + (adj >> 10), 0xdc00 + (adj & 0x3ff));
    } else {
      throw new Error("Invalid UTF-8 leading byte");
    }
  }
  return out;
}

/**
 * Decode a binary `GHFR` v2 GPU frame packet produced by Rust `encode_packet` into a
 * {@link DecodedGpuScene}.
 *
 * Uses `DataView` over the input `Uint8Array` with full bounds validation and exposes
 * `quadBytes` and texture `rgba` buffers as zero-copy slices for direct WebGL 2 upload.
 */
export function decodeGpuFramePacket(bytes: Uint8Array): DecodedGpuScene {
  if (!(bytes instanceof Uint8Array) || bytes.byteLength < GPU_PACKET_HEADER_BYTES) {
    throw new Error(
      `GHFR packet too short: got ${bytes ? bytes.byteLength : 0} bytes, need at least ${GPU_PACKET_HEADER_BYTES}`,
    );
  }

  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

  // Magic "GHFR"
  if (
    bytes[0] !== 0x47 ||
    bytes[1] !== 0x48 ||
    bytes[2] !== 0x46 ||
    bytes[3] !== 0x52
  ) {
    throw new Error("Invalid GHFR packet magic");
  }

  const version = view.getUint16(4, true);
  if (version !== GPU_PACKET_VERSION) {
    throw new Error(
      `Unsupported GHFR packet version ${version} (expected ${GPU_PACKET_VERSION})`,
    );
  }

  const flags = view.getUint16(6, true);
  const revision = readU64Le(view, 8);

  const cols = view.getUint16(16, true);
  const rows = view.getUint16(18, true);
  const width = view.getFloat32(20, true);
  const height = view.getFloat32(24, true);
  const cellWidth = view.getFloat32(28, true);
  const lineHeight = view.getFloat32(32, true);
  const padding = view.getFloat32(36, true);
  const clearColor: [number, number, number, number] = [
    view.getFloat32(40, true),
    view.getFloat32(44, true),
    view.getFloat32(48, true),
    view.getFloat32(52, true),
  ];
  const quadCount = view.getUint32(56, true);
  const glyphRunCount = view.getUint32(60, true);

  let offset: number = GPU_PACKET_HEADER_BYTES;
  const quadByteLen = quadCount * GPU_QUAD_STRIDE_BYTES;
  if (quadByteLen > bytes.byteLength - offset) {
    throw new Error(
      `Truncated GHFR quad section: need ${quadByteLen} bytes, only ${bytes.byteLength - offset} left`,
    );
  }

  const quadBytes = bytes.subarray(offset, offset + quadByteLen);
  const quads: GpuQuadInstance[] = new Array(quadCount);
  for (let i = 0; i < quadCount; i++) {
    const q = offset + i * GPU_QUAD_STRIDE_BYTES;
    quads[i] = {
      rect: [
        view.getFloat32(q, true),
        view.getFloat32(q + 4, true),
        view.getFloat32(q + 8, true),
        view.getFloat32(q + 12, true),
      ],
      color: [
        view.getFloat32(q + 16, true),
        view.getFloat32(q + 20, true),
        view.getFloat32(q + 24, true),
        view.getFloat32(q + 28, true),
      ],
      kind: view.getUint32(q + 32, true),
      params: [
        view.getFloat32(q + 36, true),
        view.getFloat32(q + 40, true),
        view.getFloat32(q + 44, true),
      ],
    };
  }
  offset += quadByteLen;

  const minRunBytes = glyphRunCount * GPU_GLYPH_RUN_HEADER_BYTES;
  if (minRunBytes > bytes.byteLength - offset) {
    throw new Error(
      `Truncated GHFR glyph run section: need at least ${minRunBytes} bytes, only ${bytes.byteLength - offset} left`,
    );
  }

  const glyphRuns: GpuGlyphRun[] = new Array(glyphRunCount);
  for (let i = 0; i < glyphRunCount; i++) {
    if (offset + GPU_GLYPH_RUN_HEADER_BYTES > bytes.byteLength) {
      throw new Error(`Truncated GHFR glyph run #${i} header`);
    }
    const col = view.getUint16(offset, true);
    const row = view.getUint16(offset + 2, true);
    const x = view.getFloat32(offset + 4, true);
    const y = view.getFloat32(offset + 8, true);
    const color: [number, number, number, number] = [
      view.getFloat32(offset + 12, true),
      view.getFloat32(offset + 16, true),
      view.getFloat32(offset + 20, true),
      view.getFloat32(offset + 24, true),
    ];
    const runFlags = view.getUint32(offset + 28, true);
    const textLen = view.getUint32(offset + 32, true);
    offset += GPU_GLYPH_RUN_HEADER_BYTES;

    if (textLen > bytes.byteLength - offset) {
      throw new Error(
        `Truncated GHFR glyph run #${i} text: need ${textLen} bytes, only ${bytes.byteLength - offset} left`,
      );
    }

    const text = decodeUtf8(bytes.subarray(offset, offset + textLen));
    offset += textLen;

    glyphRuns[i] = { col, row, x, y, color, flags: runFlags, text };
  }

  const ligatures = (flags & PACKET_FLAG.LIGATURES) !== 0;

  const imageTextures: GpuImageTexture[] = [];
  const images: GpuImagePlacement[] = [];
  if ((flags & PACKET_FLAG.HAS_IMAGES) !== 0) {
    if (offset + 8 > bytes.byteLength) {
      throw new Error("Truncated GHFR v2 image section header");
    }
    const texCount = view.getUint32(offset, true);
    const placeCount = view.getUint32(offset + 4, true);
    offset += 8;

    const minImageBytes =
      texCount * GPU_IMAGE_TEXTURE_HEADER_BYTES + placeCount * GPU_IMAGE_PLACEMENT_BYTES;
    if (minImageBytes > bytes.byteLength - offset) {
      throw new Error(
        `Truncated GHFR v2 image section: need at least ${minImageBytes} bytes, only ${bytes.byteLength - offset} left`,
      );
    }

    for (let i = 0; i < texCount; i++) {
      if (offset + GPU_IMAGE_TEXTURE_HEADER_BYTES > bytes.byteLength) {
        throw new Error(`Truncated GHFR v2 image texture #${i} header`);
      }
      const id = view.getUint32(offset, true);
      const generation = readU64Le(view, offset + 4);
      const texW = view.getUint32(offset + 12, true);
      const texH = view.getUint32(offset + 16, true);
      const rgbaLen = view.getUint32(offset + 20, true);
      offset += GPU_IMAGE_TEXTURE_HEADER_BYTES;

      const expected = texW * texH * 4;
      if (texW === 0 || texH === 0 || rgbaLen !== expected) {
        throw new Error(
          `Invalid GHFR v2 image texture #${i}: dims ${texW}x${texH} do not match rgbaLen ${rgbaLen}`,
        );
      }
      if (rgbaLen > MAX_IMAGE_RGBA_BYTES) {
        throw new Error(`GHFR v2 image texture #${i} exceeds max size (${rgbaLen})`);
      }
      if (rgbaLen > bytes.byteLength - offset) {
        throw new Error(
          `Truncated GHFR v2 image texture #${i} pixels: need ${rgbaLen} bytes, only ${bytes.byteLength - offset} left`,
        );
      }
      const rgba = bytes.subarray(offset, offset + rgbaLen);
      offset += rgbaLen;
      imageTextures.push({ id, generation, width: texW, height: texH, rgba });
    }

    const placeBytes = placeCount * GPU_IMAGE_PLACEMENT_BYTES;
    if (placeBytes > bytes.byteLength - offset) {
      throw new Error(
        `Truncated GHFR v2 image placements: need ${placeBytes} bytes, only ${bytes.byteLength - offset} left`,
      );
    }

    for (let i = 0; i < placeCount; i++) {
      const imageId = view.getUint32(offset, true);
      const imageGeneration = readU64Le(view, offset + 4);
      const rect: [number, number, number, number] = [
        view.getFloat32(offset + 12, true),
        view.getFloat32(offset + 16, true),
        view.getFloat32(offset + 20, true),
        view.getFloat32(offset + 24, true),
      ];
      const uvRect: [number, number, number, number] = [
        view.getFloat32(offset + 28, true),
        view.getFloat32(offset + 32, true),
        view.getFloat32(offset + 36, true),
        view.getFloat32(offset + 40, true),
      ];
      const layerRaw = bytes[offset + 44];
      if (
        layerRaw !== IMAGE_LAYER.BELOW_BACKGROUND &&
        layerRaw !== IMAGE_LAYER.BELOW_TEXT &&
        layerRaw !== IMAGE_LAYER.ABOVE_TEXT
      ) {
        throw new Error(`Invalid GHFR v2 image layer ${layerRaw} in placement #${i}`);
      }
      const zIndex = view.getInt32(offset + 48, true);
      offset += GPU_IMAGE_PLACEMENT_BYTES;
      images.push({
        imageId,
        imageGeneration,
        rect,
        uvRect,
        layer: layerRaw,
        zIndex,
      });
    }
  }

  let postProcessWgsl: string | null = null;
  if ((flags & PACKET_FLAG.HAS_POST_PROCESS) !== 0) {
    if (offset + 4 > bytes.byteLength) {
      throw new Error("Truncated GHFR v2 post-process WGSL length");
    }
    const wgslLen = view.getUint32(offset, true);
    offset += 4;
    if (wgslLen > MAX_POST_PROCESS_WGSL_BYTES) {
      throw new Error(`GHFR v2 post-process WGSL exceeds max size (${wgslLen})`);
    }
    if (wgslLen > bytes.byteLength - offset) {
      throw new Error(
        `Truncated GHFR v2 post-process WGSL: need ${wgslLen} bytes, only ${bytes.byteLength - offset} left`,
      );
    }
    const wgsl = decodeUtf8(bytes.subarray(offset, offset + wgslLen));
    offset += wgslLen;
    if (wgsl.length > 0) {
      postProcessWgsl = wgsl;
    }
  }

  if (offset !== bytes.byteLength) {
    throw new Error(
      `Unexpected trailing bytes in GHFR packet: ${bytes.byteLength - offset} extra bytes`,
    );
  }

  return {
    revision,
    cols,
    rows,
    width,
    height,
    cellWidth,
    lineHeight,
    padding,
    clearColor,
    quadCount,
    quadBytes,
    quads,
    glyphRuns,
    ligatures,
    images,
    imageTextures,
    postProcessWgsl,
  };
}
