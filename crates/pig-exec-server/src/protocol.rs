//! Wire protocol for `pig-exec-server` (NDJSON JSON-RPC 2.0 over stdio).
//!
//! Designed to run transparently over local subprocess pipes, `ssh <host> pig-exec-server`,
//! `docker exec -i <container> pig-exec-server`, or `wsl.exe -d <distro> pig-exec-server`.

use std::io;
use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use pig_core::task::{EnvCapabilities, FsDirEntry, FsMetadata};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: &str = "1";

/// Structured error code returned when a caller explicitly requests OS sandboxing
/// on an executor whose host cannot enforce it (fail-closed, matching Codex).
pub const ERR_SANDBOX_UNAVAILABLE: i32 = -32010;
pub const ERR_IO_NOT_FOUND: i32 = -32001;
pub const ERR_IO_PERMISSION_DENIED: i32 = -32002;
pub const ERR_IO_ALREADY_EXISTS: i32 = -32003;
pub const ERR_IO_OTHER: i32 = -32000;
pub const ERR_METHOD_NOT_FOUND: i32 = -32601;
pub const ERR_INVALID_PARAMS: i32 = -32602;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcRequest {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub io_kind: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcResponse {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    pub fn ok(id: u64, result: Value) -> Self {
        Self {
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: u64, code: i32, message: impl Into<String>) -> Self {
        Self {
            id,
            result: None,
            error: Some(RpcError {
                code,
                message: message.into(),
                io_kind: None,
            }),
        }
    }

    pub fn io_err(id: u64, error: &io::Error) -> Self {
        let (code, kind) = match error.kind() {
            io::ErrorKind::NotFound => (ERR_IO_NOT_FOUND, "not_found"),
            io::ErrorKind::PermissionDenied => (ERR_IO_PERMISSION_DENIED, "permission_denied"),
            io::ErrorKind::AlreadyExists => (ERR_IO_ALREADY_EXISTS, "already_exists"),
            _ => (ERR_IO_OTHER, "other"),
        };
        Self {
            id,
            result: None,
            error: Some(RpcError {
                code,
                message: error.to_string(),
                io_kind: Some(kind.to_string()),
            }),
        }
    }
}

impl RpcError {
    pub fn to_io_error(&self) -> io::Error {
        let kind = match self.io_kind.as_deref() {
            Some("not_found") => io::ErrorKind::NotFound,
            Some("permission_denied") => io::ErrorKind::PermissionDenied,
            Some("already_exists") => io::ErrorKind::AlreadyExists,
            _ => match self.code {
                ERR_IO_NOT_FOUND => io::ErrorKind::NotFound,
                ERR_IO_PERMISSION_DENIED => io::ErrorKind::PermissionDenied,
                ERR_IO_ALREADY_EXISTS => io::ErrorKind::AlreadyExists,
                _ => io::ErrorKind::Other,
            },
        };
        io::Error::new(kind, self.message.clone())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EnvHelloResponse {
    pub protocol_version: String,
    pub capabilities: EnvCapabilities,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireFsMetadata {
    pub len: u64,
    pub is_file: bool,
    pub is_dir: bool,
    pub is_symlink: bool,
    #[serde(default)]
    pub modified_epoch_nanos: Option<u64>,
}

impl From<FsMetadata> for WireFsMetadata {
    fn from(meta: FsMetadata) -> Self {
        let modified_epoch_nanos = meta
            .modified
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos().min(u64::MAX as u128) as u64);
        Self {
            len: meta.len,
            is_file: meta.is_file,
            is_dir: meta.is_dir,
            is_symlink: meta.is_symlink,
            modified_epoch_nanos,
        }
    }
}

impl From<WireFsMetadata> for FsMetadata {
    fn from(meta: WireFsMetadata) -> Self {
        let modified = meta
            .modified_epoch_nanos
            .map(|nanos| UNIX_EPOCH + Duration::from_nanos(nanos));
        Self {
            len: meta.len,
            is_file: meta.is_file,
            is_dir: meta.is_dir,
            is_symlink: meta.is_symlink,
            modified,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireFsDirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_file: bool,
    pub is_symlink: bool,
}

impl From<FsDirEntry> for WireFsDirEntry {
    fn from(entry: FsDirEntry) -> Self {
        Self {
            name: entry.name,
            path: entry.path.display().to_string(),
            is_dir: entry.is_dir,
            is_file: entry.is_file,
            is_symlink: entry.is_symlink,
        }
    }
}

impl From<WireFsDirEntry> for FsDirEntry {
    fn from(entry: WireFsDirEntry) -> Self {
        Self {
            name: entry.name,
            path: PathBuf::from(entry.path),
            is_dir: entry.is_dir,
            is_file: entry.is_file,
            is_symlink: entry.is_symlink,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunForegroundParams {
    pub workspace: String,
    pub workdir: String,
    pub command: String,
    pub timeout_ms: u64,
    #[serde(default)]
    pub sandbox_profile: String,
    #[serde(default)]
    pub require_sandbox: bool,
    #[serde(default)]
    pub cancel_token: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WireForegroundOutcome {
    Completed {
        output: String,
        code: i32,
        #[serde(default)]
        sandbox_backend: Option<String>,
    },
    Failed {
        message: String,
    },
    Cancelled {
        partial: String,
    },
    TimedOut {
        output: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunCapturedParams {
    pub workdir: String,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env_vars: Vec<(String, String)>,
    #[serde(default = "default_captured_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_captured_timeout_ms() -> u64 {
    15_000
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireCapturedOutput {
    pub status_code: i32,
    pub stdout_b64: String,
    pub stderr_b64: String,
}

/// Compact standard RFC-4648 base64 encoder (zero extra external crate dependencies).
pub fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Compact standard RFC-4648 base64 decoder.
pub fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    fn val(byte: u8) -> Result<u8, String> {
        match byte {
            b'A'..=b'Z' => Ok(byte - b'A'),
            b'a'..=b'z' => Ok(byte - b'a' + 26),
            b'0'..=b'9' => Ok(byte - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 byte: {}", byte as char)),
        }
    }
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.len() % 4 != 0 {
        return Err("invalid base64 length".to_string());
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks_exact(4) {
        let v0 = val(chunk[0])?;
        let v1 = val(chunk[1])?;
        out.push((v0 << 2) | (v1 >> 4));
        if chunk[2] != b'=' {
            let v2 = val(chunk[2])?;
            out.push((v1 << 4) | (v2 >> 2));
            if chunk[3] != b'=' {
                let v3 = val(chunk[3])?;
                out.push((v2 << 6) | v3);
            }
        }
    }
    Ok(out)
}
