use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use url::Url;

/// Optional environment variable pointing at an already-running local browser's
/// CDP endpoint (`auto`, `9222`, `http://127.0.0.1:9222`, or
/// `ws://127.0.0.1:9222/devtools/browser/...`).
pub const BROWSER_CDP_URL_ENV: &str = "PIG_BROWSER_CDP_URL";

/// Optional environment variable (`1` / `true`) to launch managed browsers in
/// visible headed mode by default instead of headless mode.
pub const BROWSER_HEADED_ENV: &str = "PIG_BROWSER_HEADED";

const ATTACH_HTTP_TIMEOUT: Duration = Duration::from_secs(5);

pub fn env_cdp_url() -> Option<String> {
    std::env::var(BROWSER_CDP_URL_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn env_headed_default() -> bool {
    std::env::var(BROWSER_HEADED_ENV)
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn ensure_loopback_host(url: &Url) -> Result<(), String> {
    let Some(host) = url.host_str() else {
        return Err("CDP URL is missing a host".to_string());
    };
    let clean = host.trim_start_matches('[').trim_end_matches(']');
    let is_loopback = clean.eq_ignore_ascii_case("localhost")
        || clean
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !is_loopback {
        return Err(format!(
            "Blocked non-loopback CDP URL host `{host}` (attaching is restricted to localhost / 127.0.0.1 / ::1)"
        ));
    }
    Ok(())
}

/// Parse a Chromium `DevToolsActivePort` file (line 1: port, line 2: `/devtools/browser/...`).
pub(crate) fn parse_devtools_active_port(content: &str) -> Option<(u16, String)> {
    let mut lines = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let port: u16 = lines.next()?.parse().ok()?;
    let path = lines.next()?;
    if !path.starts_with('/') {
        return None;
    }
    Some((port, path.to_string()))
}

#[cfg(target_os = "windows")]
fn devtools_active_port_candidates() -> Vec<PathBuf> {
    let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return Vec::new();
    };
    [
        r"Google\Chrome\User Data\DevToolsActivePort",
        r"Google\Chrome Beta\User Data\DevToolsActivePort",
        r"Google\Chrome SxS\User Data\DevToolsActivePort",
        r"Microsoft\Edge\User Data\DevToolsActivePort",
        r"Microsoft\Edge Beta\User Data\DevToolsActivePort",
        r"BraveSoftware\Brave-Browser\User Data\DevToolsActivePort",
        r"Chromium\User Data\DevToolsActivePort",
    ]
    .into_iter()
    .map(|rel| local_app_data.join(rel))
    .collect()
}

#[cfg(target_os = "macos")]
fn devtools_active_port_candidates() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let app_support = home.join("Library/Application Support");
    [
        "Google/Chrome/DevToolsActivePort",
        "Google/Chrome Beta/DevToolsActivePort",
        "Google/Chrome Canary/DevToolsActivePort",
        "Microsoft Edge/DevToolsActivePort",
        "BraveSoftware/Brave-Browser/DevToolsActivePort",
        "Chromium/DevToolsActivePort",
    ]
    .into_iter()
    .map(|rel| app_support.join(rel))
    .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn devtools_active_port_candidates() -> Vec<PathBuf> {
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    let Some(base) = config_home else {
        return Vec::new();
    };
    [
        "google-chrome/DevToolsActivePort",
        "google-chrome-beta/DevToolsActivePort",
        "microsoft-edge/DevToolsActivePort",
        "BraveSoftware/Brave-Browser/DevToolsActivePort",
        "chromium/DevToolsActivePort",
    ]
    .into_iter()
    .map(|rel| base.join(rel))
    .collect()
}

fn discover_active_port_ws_url(expected_port: Option<u16>) -> Option<String> {
    discover_active_port_from_paths(&devtools_active_port_candidates(), expected_port)
}

fn discover_active_port_from_paths(paths: &[PathBuf], expected_port: Option<u16>) -> Option<String> {
    for path in paths {
        if let Some((port, ws_path)) = read_active_port_file(path) {
            if expected_port.is_none_or(|want| want == port) {
                return Some(format!("ws://127.0.0.1:{port}{ws_path}"));
            }
        }
    }
    None
}

fn read_active_port_file(path: &Path) -> Option<(u16, String)> {
    let content = std::fs::read_to_string(path).ok()?;
    parse_devtools_active_port(&content)
}

/// Normalize a user-supplied CDP endpoint (`auto`, `9222`,
/// `http://127.0.0.1:9222`, or `ws://127.0.0.1:9222/devtools/browser/...`) into
/// a concrete WebSocket debugger URL. Only loopback hosts are permitted.
///
/// Supports both:
/// - Chrome 136+ `chrome://inspect/#remote-debugging` (`DevToolsActivePort`
///   file discovery, where HTTP `/json/version` intentionally returns 404), and
/// - Traditional `--remote-debugging-port=<port>` (`GET /json/version`).
pub async fn resolve_cdp_ws_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        if let Some(ws_url) = discover_active_port_ws_url(None) {
            return Ok(ws_url);
        }
        // Fallback to standard default port 9222 `/json/version`.
        let default_url = Url::parse("http://127.0.0.1:9222").expect("valid default URL");
        return fetch_ws_url_from_json_version(&default_url).await;
    }

    let normalized = if trimmed.chars().all(|c| c.is_ascii_digit()) {
        format!("http://127.0.0.1:{trimmed}")
    } else if !trimmed.contains("://") {
        format!("http://{trimmed}")
    } else {
        trimmed.to_string()
    };

    let url = Url::parse(&normalized)
        .map_err(|error| format!("Invalid CDP URL `{trimmed}`: {error}"))?;
    ensure_loopback_host(&url)?;

    match url.scheme() {
        "ws" | "wss" => Ok(url.to_string()),
        "http" => {
            let port = url.port_or_known_default().unwrap_or(9222);
            // Try `/json/version` first for explicit HTTP endpoints (works with
            // custom `--user-data-dir` instances), then fall back to the
            // Chrome 136+ `DevToolsActivePort` file for that port (where
            // `/json/version` intentionally returns 404).
            match fetch_ws_url_from_json_version(&url).await {
                Ok(ws) => Ok(ws),
                Err(http_err) => {
                    if let Some(ws) = discover_active_port_ws_url(Some(port)) {
                        Ok(ws)
                    } else {
                        Err(http_err)
                    }
                }
            }
        }
        other => Err(format!(
            "Unsupported CDP URL scheme `{other}:` (use `auto`, `http://127.0.0.1:<port>`, or `ws://127.0.0.1:<port>/...`)"
        )),
    }
}

async fn fetch_ws_url_from_json_version(base: &Url) -> Result<String, String> {
    let host = base
        .host_str()
        .ok_or_else(|| "CDP URL missing host".to_string())?;
    let port = base.port_or_known_default().unwrap_or(9222);
    let clean_host = host.trim_start_matches('[').trim_end_matches(']');
    let addr = if clean_host.contains(':') {
        format!("[{clean_host}]:{port}")
    } else {
        format!("{clean_host}:{port}")
    };

    let response = tokio::time::timeout(ATTACH_HTTP_TIMEOUT, async {
        let mut stream = TcpStream::connect(&addr).await.map_err(|error| {
            format!(
                "Could not reach local browser CDP endpoint at {addr}: {error}. \
                 Enable remote debugging in chrome://inspect/#remote-debugging or launch Chrome/Edge with `--remote-debugging-port={port}`."
            )
        })?;
        let request = format!(
            "GET /json/version HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|error| format!("Failed sending /json/version request: {error}"))?;

        let mut buf = Vec::with_capacity(1024);
        let mut chunk = [0u8; 1024];
        let mut header_end: Option<usize> = None;
        let mut content_length: Option<usize> = None;

        loop {
            let n = stream
                .read(&mut chunk)
                .await
                .map_err(|error| format!("Failed reading /json/version response: {error}"))?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if header_end.is_none()
                && let Some(pos) = find_header_end(&buf)
            {
                header_end = Some(pos);
                let headers = String::from_utf8_lossy(&buf[..pos]);
                content_length = parse_content_length(&headers);
            }
            if let (Some(end), Some(len)) = (header_end, content_length)
                && buf.len() >= end + len
            {
                break;
            }
        }
        Ok::<Vec<u8>, String>(buf)
    })
    .await
    .map_err(|_| format!("Timed out connecting to local browser CDP endpoint at {addr}"))??;

    let text = String::from_utf8_lossy(&response);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))
        .ok_or_else(|| "Malformed HTTP response from browser /json/version".to_string())?;
    let status_line = head.lines().next().unwrap_or("");
    if !status_line.contains(" 200 ") {
        return Err(format!(
            "Browser endpoint {addr}/json/version returned `{status_line}` (Chrome 136+ disables HTTP /json/version; ensure DevToolsActivePort exists or pass the ws:// URL directly)"
        ));
    }
    let json: Value = serde_json::from_str(body.trim())
        .map_err(|error| format!("Invalid JSON from /json/version: {error}"))?;
    let ws = json
        .get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .ok_or_else(|| "Browser /json/version did not include `webSocketDebuggerUrl`".to_string())?;
    let ws_url = Url::parse(ws)
        .map_err(|error| format!("Invalid webSocketDebuggerUrl `{ws}`: {error}"))?;
    ensure_loopback_host(&ws_url)?;
    Ok(ws_url.to_string())
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
        return Some(pos + 4);
    }
    buf.windows(2).position(|w| w == b"\n\n").map(|pos| pos + 2)
}

fn parse_content_length(headers: &str) -> Option<usize> {
    for line in headers.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            return value.trim().parse::<usize>().ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn blocks_non_loopback_cdp_urls() {
        assert!(resolve_cdp_ws_url("http://192.168.1.50:9222").await.is_err());
        assert!(resolve_cdp_ws_url("ws://evil.example.com:9222/devtools/browser/1").await.is_err());
        assert!(resolve_cdp_ws_url("http://169.254.169.254:9222").await.is_err());
    }

    #[test]
    fn parses_chrome_136_devtools_active_port_file() {
        let parsed = parse_devtools_active_port(
            "9222\n/devtools/browser/3f7f8e02-c098-4c61-b374-323ccebcc146\n",
        );
        assert_eq!(
            parsed,
            Some((
                9222,
                "/devtools/browser/3f7f8e02-c098-4c61-b374-323ccebcc146".to_string()
            ))
        );
        assert_eq!(parse_devtools_active_port("invalid"), None);
    }

    #[test]
    fn discovers_ws_url_from_active_port_path_matching_port() {
        let dir = std::env::temp_dir().join(format!(
            "pig-browser-active-port-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("DevToolsActivePort");
        std::fs::write(&file, "9333\r\n/devtools/browser/test-id\r\n").expect("write");

        let any = discover_active_port_from_paths(&[file.clone()], None);
        assert_eq!(
            any.as_deref(),
            Some("ws://127.0.0.1:9333/devtools/browser/test-id")
        );
        let matched = discover_active_port_from_paths(&[file.clone()], Some(9333));
        assert_eq!(
            matched.as_deref(),
            Some("ws://127.0.0.1:9333/devtools/browser/test-id")
        );
        let mismatch = discover_active_port_from_paths(&[file], Some(9222));
        assert_eq!(mismatch, None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn resolves_ws_url_directly_and_via_json_version() {
        let direct = resolve_cdp_ws_url("ws://127.0.0.1:9222/devtools/browser/test")
            .await
            .expect("direct ws url");
        assert_eq!(direct, "ws://127.0.0.1:9222/devtools/browser/test");

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let expected_ws = format!("ws://127.0.0.1:{port}/devtools/browser/mock-guid");
        let body = format!(r#"{{"webSocketDebuggerUrl":"{expected_ws}"}}"#);
        let server = tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut req = [0u8; 512];
                let _ = socket.read(&mut req).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let resolved = resolve_cdp_ws_url(&format!("http://127.0.0.1:{port}"))
            .await
            .expect("resolve /json/version");
        assert_eq!(resolved, expected_ws);
        server.abort();
    }
}
