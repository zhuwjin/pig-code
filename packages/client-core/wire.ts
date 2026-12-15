import { gunzipSync, gzipSync } from "zlib";

export const WS_COMPRESSION_HEADER = "X-Pig-Compression";
export const WS_COMPRESSION_GZIP = "gzip";
export const WS_COMPRESSION_THRESHOLD_BYTES = 1024;

const GZIP_MAGIC_0 = 0x1f;
const GZIP_MAGIC_1 = 0x8b;

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

/** Returns true when `bytes` begins with the RFC 1952 gzip header magic bytes. */
export function isGzipPayload(bytes: Uint8Array): boolean {
  return bytes.byteLength >= 2 && bytes[0] === GZIP_MAGIC_0 && bytes[1] === GZIP_MAGIC_1;
}

/**
 * Decode an incoming WebSocket frame (plain UTF-8 string, raw UTF-8 binary JSON,
 * or gzip-compressed binary JSON) back into its UTF-8 JSON string.
 */
export function decodeWireFrame(frame: string | Uint8Array): string {
  if (typeof frame === "string") return frame;
  if (isGzipPayload(frame)) {
    const inflated = gunzipSync(frame);
    return textDecoder.decode(inflated);
  }
  return textDecoder.decode(frame);
}

/**
 * Encode an outbound JSON string for WebSocket transmission.
 * Small payloads stay uncompressed text; when `compress` is enabled and the
 * UTF-8 payload is at least `WS_COMPRESSION_THRESHOLD_BYTES`, compresses with
 * fast gzip and sends binary only if it actually reduces byte size.
 */
export function encodeWireFrame(json: string, compress: boolean): string | Uint8Array {
  if (!compress) return json;
  const raw = textEncoder.encode(json);
  if (raw.byteLength < WS_COMPRESSION_THRESHOLD_BYTES) return json;
  const compressed = gzipSync(raw, { level: 1 });
  return compressed.byteLength < raw.byteLength ? compressed : json;
}
