//! Negotiated gzip compression framing for Pig Code WebSocket connections.
//!
//! Small JSON frames stay plain UTF-8 text (`EncodedWireFrame::Text`) to avoid
//! per-delta compression overhead. Once a connection negotiates gzip (via the
//! `X-Pig-Compression: gzip` header or `?compress=gzip` query parameter), frames
//! at or above [`WS_COMPRESSION_THRESHOLD_BYTES`] are gzip-compressed into
//! binary WebSocket frames (`EncodedWireFrame::Binary`) whenever compression
//! actually reduces the byte count.
//!
//! Decoding is self-describing: binary frames beginning with the RFC 1952 gzip
//! magic bytes (`[0x1f, 0x8b]`) are inflated up to [`WS_MAX_DECOMPRESSED_BYTES`],
//! while other binary frames are decoded as raw UTF-8 JSON for backwards
//! compatibility.

use std::io::{Read as _, Write as _};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// HTTP WebSocket upgrade header used to advertise and confirm compression.
pub const WS_COMPRESSION_HEADER: &str = "x-pig-compression";

/// URL query parameter alternative for browsers that cannot attach custom
/// WebSocket handshake headers (`?compress=gzip`).
pub const WS_COMPRESSION_QUERY_PARAM: &str = "compress";

/// Canonical token identifying gzip frame compression.
pub const WS_COMPRESSION_GZIP: &str = "gzip";

/// Minimum serialized UTF-8 byte length before gzip compression is attempted.
pub const WS_COMPRESSION_THRESHOLD_BYTES: usize = 1024;

/// Upper bound on inflated frame size (64 MiB) to guard against zip bombs.
pub const WS_MAX_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;

/// RFC 1952 gzip header magic bytes.
pub const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// Negotiated per-connection WebSocket frame compression mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WireCompression {
    #[default]
    None,
    Gzip,
}

impl WireCompression {
    /// Returns the wire token (`"gzip"`) when compression is active.
    pub const fn as_token(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Gzip => Some(WS_COMPRESSION_GZIP),
        }
    }
}

/// Outbound WebSocket frame produced by [`encode_json_frame`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncodedWireFrame {
    Text(String),
    Binary(Vec<u8>),
}

/// Negotiate compression from an HTTP upgrade header value and/or URL query string.
pub fn negotiate_compression(header_value: Option<&str>, query: Option<&str>) -> WireCompression {
    if header_value.is_some_and(header_lists_gzip) || query.is_some_and(query_requests_gzip) {
        WireCompression::Gzip
    } else {
        WireCompression::None
    }
}

fn header_lists_gzip(value: &str) -> bool {
    value
        .split(',')
        .any(|part| part.trim().eq_ignore_ascii_case(WS_COMPRESSION_GZIP))
}

fn query_requests_gzip(query: &str) -> bool {
    query.split('&').any(|pair| {
        let Some((key, value)) = pair.split_once('=') else {
            return false;
        };
        key == WS_COMPRESSION_QUERY_PARAM
            && value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case(WS_COMPRESSION_GZIP))
    })
}

/// Returns `true` when `bytes` begins with the RFC 1952 gzip magic header.
pub fn is_gzip_payload(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == GZIP_MAGIC[0] && bytes[1] == GZIP_MAGIC[1]
}

/// Serialize `value` as JSON and optionally gzip-compress it into a binary frame
/// when `compression == WireCompression::Gzip`, the serialized payload is at
/// least [`WS_COMPRESSION_THRESHOLD_BYTES`], and compression shrinks the payload.
pub fn encode_json_frame<T: Serialize>(
    value: &T,
    compression: WireCompression,
) -> Result<EncodedWireFrame, String> {
    let json = serde_json::to_string(value).map_err(|error| error.to_string())?;
    encode_json_string(json, compression)
}

/// Encode an already-serialized JSON string using the negotiated compression mode.
pub fn encode_json_string(
    json: String,
    compression: WireCompression,
) -> Result<EncodedWireFrame, String> {
    if compression != WireCompression::Gzip || json.len() < WS_COMPRESSION_THRESHOLD_BYTES {
        return Ok(EncodedWireFrame::Text(json));
    }
    let mut encoder = GzEncoder::new(Vec::with_capacity(json.len() / 3), Compression::fast());
    encoder
        .write_all(json.as_bytes())
        .map_err(|error| format!("gzip compress failed: {error}"))?;
    let compressed = encoder
        .finish()
        .map_err(|error| format!("gzip finish failed: {error}"))?;
    if compressed.len() < json.len() {
        Ok(EncodedWireFrame::Binary(compressed))
    } else {
        Ok(EncodedWireFrame::Text(json))
    }
}

/// Decode a JSON value from a WebSocket text frame.
pub fn decode_text_json<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|error| error.to_string())
}

/// Decode a JSON value from a WebSocket binary frame, inflating gzip payloads
/// up to [`WS_MAX_DECOMPRESSED_BYTES`] when the gzip header is present.
pub fn decode_binary_json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    if is_gzip_payload(bytes) {
        let inflated = gunzip_bounded(bytes, WS_MAX_DECOMPRESSED_BYTES)?;
        serde_json::from_slice(&inflated).map_err(|error| error.to_string())
    } else {
        serde_json::from_slice(bytes).map_err(|error| error.to_string())
    }
}

/// Inflate a gzip payload while enforcing an upper bound on decompressed bytes.
pub fn gunzip_bounded(bytes: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    let decoder = GzDecoder::new(bytes);
    let mut limited = decoder.take((max_bytes as u64).saturating_add(1));
    let mut out = Vec::new();
    limited
        .read_to_end(&mut out)
        .map_err(|error| format!("gzip decompress failed: {error}"))?;
    if out.len() > max_bytes {
        return Err(format!(
            "compressed frame exceeds {max_bytes} byte decompressed limit"
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct SamplePayload {
        kind: String,
        body: String,
    }

    #[test]
    fn negotiates_compression_from_header_or_query() {
        assert_eq!(negotiate_compression(None, None), WireCompression::None);
        assert_eq!(
            negotiate_compression(Some("gzip"), None),
            WireCompression::Gzip
        );
        assert_eq!(
            negotiate_compression(Some("br, GZIP"), None),
            WireCompression::Gzip
        );
        assert_eq!(
            negotiate_compression(None, Some("token=abc&compress=gzip")),
            WireCompression::Gzip
        );
        assert_eq!(
            negotiate_compression(Some("identity"), Some("token=abc")),
            WireCompression::None
        );
    }

    #[test]
    fn small_frames_stay_uncompressed_text() {
        let payload = SamplePayload {
            kind: "delta".to_string(),
            body: "hello world".to_string(),
        };
        let frame = encode_json_frame(&payload, WireCompression::Gzip).expect("encode");
        assert!(matches!(frame, EncodedWireFrame::Text(_)));
    }

    #[test]
    fn large_json_frames_compress_substantially_and_roundtrip() {
        let repeated = "fn handle_request(ctx: &Context) -> Result<(), Error> { Ok(()) }\n"
            .repeat(800);
        let payload = SamplePayload {
            kind: "snapshot".to_string(),
            body: repeated,
        };
        let raw_len = serde_json::to_string(&payload).expect("json").len();
        let frame = encode_json_frame(&payload, WireCompression::Gzip).expect("encode");
        let EncodedWireFrame::Binary(bytes) = frame else {
            panic!("expected compressed binary frame for large JSON payload");
        };
        assert!(is_gzip_payload(&bytes));
        assert!(
            bytes.len() * 5 < raw_len,
            "expected at least 5:1 compression, got {} -> {}",
            raw_len,
            bytes.len()
        );
        let decoded: SamplePayload = decode_binary_json(&bytes).expect("decode");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn raw_binary_json_remains_decodable() {
        let payload = SamplePayload {
            kind: "legacy".to_string(),
            body: "raw utf8 bytes".to_string(),
        };
        let raw = serde_json::to_vec(&payload).expect("vec");
        assert!(!is_gzip_payload(&raw));
        let decoded: SamplePayload = decode_binary_json(&raw).expect("decode");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn gunzip_bounded_rejects_oversized_payloads() {
        let big = vec![b'a'; 8192];
        let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&big).expect("write");
        let compressed = encoder.finish().expect("finish");

        let err = gunzip_bounded(&compressed, 1024).expect_err("must reject bomb");
        assert!(err.contains("1024 byte"));
    }
}
