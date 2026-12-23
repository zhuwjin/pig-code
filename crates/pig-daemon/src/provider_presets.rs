//! Remote provider-presets catalog with local disk cache and built-in fallback.
//!
//! Fetches `packages/client-core/presets/providers.json` from the main Pig Code
//! repository (or `PIG_PROVIDER_PRESETS_URL` when overridden) so new providers
//! and models appear in clients without shipping an app update.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_PRESETS_URL: &str =
    "https://raw.githubusercontent.com/zhuwjin/pig-code/main/packages/client-core/presets/providers.json";
const CACHE_FILE_NAME: &str = "provider-presets-cache.json";
const CACHE_SCHEMA: u32 = 1;
pub const CACHE_TTL_SECS: u64 = 12 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedPresets {
    schema: u32,
    fetched_at: u64,
    presets: Vec<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderPresetsResponse {
    pub presets: Option<Vec<Value>>,
    pub source: &'static str,
    pub fetched_at: Option<u64>,
    pub error: Option<String>,
}

pub fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CACHE_FILE_NAME)
}

pub fn presets_url() -> String {
    std::env::var("PIG_PROVIDER_PRESETS_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_PRESETS_URL.to_string())
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Validate that the downloaded JSON is a non-empty array of provider presets
/// with the required fields, preventing HTML error pages or broken payloads
/// from clobbering a good local cache.
pub fn parse_presets_json(raw: &str) -> Result<Vec<Value>, String> {
    let parsed: Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid provider presets JSON: {e}"))?;
    let Some(items) = parsed.as_array() else {
        return Err("provider presets payload must be a JSON array".to_string());
    };
    if items.is_empty() {
        return Err("provider presets array is empty".to_string());
    }
    let mut valid = Vec::with_capacity(items.len());
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let has_name = obj
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        let has_url = obj
            .get("base_url")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        let has_format = obj
            .get("api_format")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        let has_models = obj.get("models").and_then(Value::as_array).is_some();
        if has_name && has_url && has_format && has_models {
            valid.push(item.clone());
        }
    }
    if valid.is_empty() {
        return Err("provider presets JSON contained no valid entries".to_string());
    }
    Ok(valid)
}

pub fn load_cache(path: &Path) -> Option<(u64, Vec<Value>)> {
    let bytes = std::fs::read(path).ok()?;
    let cached: CachedPresets = serde_json::from_slice(&bytes).ok()?;
    if cached.schema != CACHE_SCHEMA || cached.presets.is_empty() {
        return None;
    }
    Some((cached.fetched_at, cached.presets))
}

pub fn save_cache(path: &Path, fetched_at: u64, presets: &[Value]) -> Result<(), String> {
    let payload = CachedPresets {
        schema: CACHE_SCHEMA,
        fetched_at,
        presets: presets.to_vec(),
    };
    let bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    pig_core::config::write_private_file(path, &bytes)
        .map_err(|e| format!("failed to persist provider presets cache: {e:?}"))
}

pub async fn fetch_from_url(url: &str) -> Result<Vec<Value>, String> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(15))
        .user_agent(format!("pig-daemon/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("failed to build HTTP client: {e}"))?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("failed to fetch provider presets: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let raw = response
        .text()
        .await
        .map_err(|e| format!("failed to read provider presets response: {e}"))?;
    parse_presets_json(&raw)
}

/// Resolve provider presets with SWR disk caching:
/// - `selftest`: never touches the network; returns disk cache or `builtin`.
/// - `force_refresh`: fetches immediately and updates disk cache; falls back to
///   cache/builtin on error while surfacing the error message.
/// - default: serves fresh cache immediately; serves stale cache while
///   refreshing in the background; fetches inline on cold cache.
pub async fn load_presets(
    data_dir: &Path,
    force_refresh: bool,
    selftest: bool,
) -> ProviderPresetsResponse {
    let path = cache_path(data_dir);
    let cached = tokio::task::spawn_blocking({
        let path = path.clone();
        move || load_cache(&path)
    })
    .await
    .ok()
    .flatten();

    if selftest {
        return match cached {
            Some((fetched_at, presets)) => ProviderPresetsResponse {
                presets: Some(presets),
                source: "cache",
                fetched_at: Some(fetched_at),
                error: None,
            },
            None => ProviderPresetsResponse {
                presets: None,
                source: "builtin",
                fetched_at: None,
                error: None,
            },
        };
    }

    let url = presets_url();
    if force_refresh {
        match fetch_from_url(&url).await {
            Ok(presets) => {
                let now = unix_now();
                let save_path = path.clone();
                let for_save = presets.clone();
                let _ = tokio::task::spawn_blocking(move || save_cache(&save_path, now, &for_save))
                    .await;
                return ProviderPresetsResponse {
                    presets: Some(presets),
                    source: "remote",
                    fetched_at: Some(now),
                    error: None,
                };
            }
            Err(err) => {
                return match cached {
                    Some((fetched_at, presets)) => ProviderPresetsResponse {
                        presets: Some(presets),
                        source: "cache",
                        fetched_at: Some(fetched_at),
                        error: Some(err),
                    },
                    None => ProviderPresetsResponse {
                        presets: None,
                        source: "builtin",
                        fetched_at: None,
                        error: Some(err),
                    },
                };
            }
        }
    }

    let now = unix_now();
    if let Some((fetched_at, presets)) = cached {
        if now.saturating_sub(fetched_at) >= CACHE_TTL_SECS {
            let bg_path = path.clone();
            let bg_url = url.clone();
            tokio::spawn(async move {
                if let Ok(fresh) = fetch_from_url(&bg_url).await {
                    let ts = unix_now();
                    let _ =
                        tokio::task::spawn_blocking(move || save_cache(&bg_path, ts, &fresh)).await;
                }
            });
        }
        return ProviderPresetsResponse {
            presets: Some(presets),
            source: "cache",
            fetched_at: Some(fetched_at),
            error: None,
        };
    }

    // Cold cache: attempt one fast inline fetch so fresh presets appear right away.
    match fetch_from_url(&url).await {
        Ok(presets) => {
            let ts = unix_now();
            let save_path = path.clone();
            let for_save = presets.clone();
            let _ =
                tokio::task::spawn_blocking(move || save_cache(&save_path, ts, &for_save)).await;
            ProviderPresetsResponse {
                presets: Some(presets),
                source: "remote",
                fetched_at: Some(ts),
                error: None,
            }
        }
        Err(_) => ProviderPresetsResponse {
            presets: None,
            source: "builtin",
            fetched_at: None,
            error: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn validates_presets_json_and_rejects_broken_payloads() {
        let valid = r#"[{"name":"Test","icon":"openai","base_url":"https://api.example.com/v1","api_format":"OpenAiChat","key_url":"https://example.com","models":[]}]"#;
        let parsed = parse_presets_json(valid).expect("valid preset array");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0]["name"], "Test");

        assert!(parse_presets_json("<html>502 Bad Gateway</html>").is_err());
        assert!(parse_presets_json("[]").is_err());
        assert!(parse_presets_json(r#"[{"name":"MissingFields"}]"#).is_err());
    }

    #[tokio::test]
    async fn fetches_and_caches_remote_presets_from_http() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock presets server");
        let addr = listener.local_addr().expect("local addr");
        let body = r#"[{"name":"Remote AI","icon":"openai","base_url":"https://remote.example/v1","api_format":"OpenAiChat","key_url":"https://remote.example/keys","models":[{"id":"remote-1","context":128000,"max_output":8192}]}]"#;

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(resp.as_bytes()).await.expect("write");
            let _ = socket.shutdown().await;
        });

        let fetched = fetch_from_url(&format!("http://{addr}/providers.json"))
            .await
            .expect("fetch succeeds");
        assert_eq!(fetched.len(), 1);
        assert_eq!(fetched[0]["name"], "Remote AI");

        let dir = std::env::temp_dir().join(format!(
            "pig-provider-presets-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let cache = cache_path(&dir);
        save_cache(&cache, 12345, &fetched).expect("save cache");
        let (ts, loaded) = load_cache(&cache).expect("load cache");
        assert_eq!(ts, 12345);
        assert_eq!(loaded[0]["name"], "Remote AI");

        let _ = std::fs::remove_dir_all(&dir);
        server.await.expect("server done");
    }
}
