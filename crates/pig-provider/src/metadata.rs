/// Normalized token usage for one provider response.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProviderUsage {
    /// Non-cached, non-cache-creation input tokens.
    pub input: u64,
    pub cache_read: u64,
    /// Prompt-cache creation input tokens (e.g. Anthropic `cache_creation_input_tokens`).
    pub cache_write: u64,
    pub output: u64,
    pub used: u64,
    pub total: u64,
    pub reasoning_output: u64,
}

/// Standard HTTP rate-limit window snapshot reported by provider response headers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProviderRateLimit {
    pub requests_limit: Option<u64>,
    pub requests_remaining: Option<u64>,
    pub requests_reset: Option<String>,
    pub tokens_limit: Option<u64>,
    pub tokens_remaining: Option<u64>,
    pub tokens_reset: Option<String>,
}

impl ProviderRateLimit {
    fn from_headers(headers: &reqwest::header::HeaderMap) -> Option<Self> {
        let parsed = Self {
            requests_limit: header_u64(
                headers,
                &[
                    "anthropic-ratelimit-requests-limit",
                    "x-ratelimit-limit-requests",
                ],
            ),
            requests_remaining: header_u64(
                headers,
                &[
                    "anthropic-ratelimit-requests-remaining",
                    "x-ratelimit-remaining-requests",
                ],
            ),
            requests_reset: header_value(
                headers,
                &[
                    "anthropic-ratelimit-requests-reset",
                    "x-ratelimit-reset-requests",
                ],
            ),
            tokens_limit: header_u64(
                headers,
                &[
                    "anthropic-ratelimit-tokens-limit",
                    "x-ratelimit-limit-tokens",
                ],
            ),
            tokens_remaining: header_u64(
                headers,
                &[
                    "anthropic-ratelimit-tokens-remaining",
                    "x-ratelimit-remaining-tokens",
                ],
            ),
            tokens_reset: header_value(
                headers,
                &[
                    "anthropic-ratelimit-tokens-reset",
                    "x-ratelimit-reset-tokens",
                ],
            ),
        };
        let has_any = parsed.requests_limit.is_some()
            || parsed.requests_remaining.is_some()
            || parsed.tokens_limit.is_some()
            || parsed.tokens_remaining.is_some();
        has_any.then_some(parsed)
    }
}

/// Provider-supplied response identifiers. HTTP request/trace IDs, CDN rays,
/// and the response body's object ID are distinct namespaces and are never
/// synthesized locally.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProviderResponseMetadata {
    pub http_status: Option<u16>,
    pub request_id: Option<String>,
    pub trace_id: Option<String>,
    pub response_id: Option<String>,
    pub cf_ray: Option<String>,
    pub rate_limit: Option<ProviderRateLimit>,
}

impl ProviderResponseMetadata {
    pub(crate) fn from_response(response: &reqwest::Response) -> Self {
        Self::from_headers(response.status(), response.headers())
    }

    fn from_headers(status: reqwest::StatusCode, headers: &reqwest::header::HeaderMap) -> Self {
        Self {
            http_status: Some(status.as_u16()),
            request_id: header_value(headers, &["x-request-id", "request-id"]),
            trace_id: header_value(headers, &["x-trace-id", "x-cloud-trace-context"]),
            response_id: None,
            cf_ray: header_value(headers, &["cf-ray"]),
            rate_limit: ProviderRateLimit::from_headers(headers),
        }
    }
}

fn header_u64(headers: &reqwest::header::HeaderMap, names: &[&str]) -> Option<u64> {
    header_value(headers, names)?.parse::<u64>().ok()
}

fn header_value(headers: &reqwest::header::HeaderMap, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        headers
            .get(*name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

    #[test]
    fn response_ids_use_explicit_header_fallbacks() {
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("request-id"),
            HeaderValue::from_static("request-fallback"),
        );
        headers.insert(
            HeaderName::from_static("x-cloud-trace-context"),
            HeaderValue::from_static("cloud-trace"),
        );
        headers.insert(
            HeaderName::from_static("cf-ray"),
            HeaderValue::from_static("cdn-ray"),
        );
        let metadata = ProviderResponseMetadata::from_headers(
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            &headers,
        );
        assert_eq!(metadata.http_status, Some(429));
        assert_eq!(metadata.request_id.as_deref(), Some("request-fallback"));
        assert_eq!(metadata.trace_id.as_deref(), Some("cloud-trace"));
        assert_eq!(metadata.cf_ray.as_deref(), Some("cdn-ray"));
        assert_eq!(metadata.response_id, None);
    }

    #[test]
    fn primary_headers_win_and_empty_values_are_missing() {
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("x-request-id"),
            HeaderValue::from_static("primary-request"),
        );
        headers.insert(
            HeaderName::from_static("request-id"),
            HeaderValue::from_static("fallback-request"),
        );
        headers.insert(
            HeaderName::from_static("x-trace-id"),
            HeaderValue::from_static("   "),
        );
        let metadata = ProviderResponseMetadata::from_headers(reqwest::StatusCode::OK, &headers);
        assert_eq!(metadata.request_id.as_deref(), Some("primary-request"));
        assert_eq!(metadata.trace_id, None);
    }
}
