// ---------------- Client identity & protocol headers ----------------

use crate::chat::ResolvedModel;
use crate::endpoint::{
    fallback_opencode_id, format_opencode_session_id, opencode_session_header_supported,
};

/// The thinking beta Anthropic requires when interleaved thinking is enabled.
const ANTHROPIC_INTERLEAVED_THINKING_BETA: &str = "interleaved-thinking-2025-05-14";

/// The PDF beta required by native document blocks.
const ANTHROPIC_PDF_BETA: &str = "pdfs-2024-09-25";

/// Standard RFC 9110 product User-Agent identifying Pig Code.
pub(crate) const fn client_user_agent() -> &'static str {
    concat!("PigCode/", env!("CARGO_PKG_VERSION"))
}

/// Resolve the `x-opencode-session` header value for a model request.
/// Uses the explicit session ID if populated (allowing local mock tests without
/// faking hostnames), or falls back to a generated `ses_aux_...` ID whenever
/// the target host is `opencode.ai` so OpenCode Go never rejects with
/// `MissingSessionID`.
pub(crate) fn resolve_opencode_session_id(config: &ResolvedModel) -> Option<String> {
    if let Some(id) = config
        .opencode_session_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        return Some(format_opencode_session_id(id));
    }
    opencode_session_header_supported(&config.base_url).then(|| fallback_opencode_id("aux"))
}

/// Minimal header rows shared across model API calls, plus functional
/// Anthropic beta headers and optional `x-opencode-session` routing header.
/// Pure so tests can assert the wire shape without issuing requests.
fn client_header_rows(
    anthropic: bool,
    thinking: bool,
    pdf: bool,
    opencode_session: Option<&str>,
) -> Vec<(&'static str, String)> {
    let mut rows = vec![
        ("user-agent", client_user_agent().to_string()),
        ("accept", "application/json".to_string()),
    ];
    if let Some(session_id) = opencode_session
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        rows.push(("x-opencode-session", session_id.to_string()));
    }
    if anthropic {
        let betas: Vec<&str> = [
            thinking.then_some(ANTHROPIC_INTERLEAVED_THINKING_BETA),
            pdf.then_some(ANTHROPIC_PDF_BETA),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !betas.is_empty() {
            rows.push(("anthropic-beta", betas.join(",")));
        }
    }
    rows
}

/// Apply [`client_header_rows`] to a request builder (auth and content-type
/// stay with the caller).
pub(crate) fn apply_client_headers(
    builder: reqwest::RequestBuilder,
    anthropic: bool,
    thinking: bool,
    pdf: bool,
    opencode_session: Option<&str>,
) -> reqwest::RequestBuilder {
    let mut builder = builder;
    for (name, value) in client_header_rows(anthropic, thinking, pdf, opencode_session) {
        builder = builder.header(name, value);
    }
    builder
}

#[cfg(test)]
mod tests {
    use super::{client_header_rows, client_user_agent, resolve_opencode_session_id};
    use crate::chat::test_model;
    use pig_protocol::ApiFormat;

    #[test]
    fn client_header_rows_are_minimal_and_accurate() {
        let openai = client_header_rows(false, false, false, None);
        assert_eq!(
            openai,
            vec![
                ("user-agent", client_user_agent().to_string()),
                ("accept", "application/json".to_string()),
            ]
        );
        assert!(
            openai.iter().all(|(k, _)| !k.starts_with("x-stainless-")
                && *k != "anthropic-dangerous-direct-browser-access"
                && *k != "x-opencode-session"),
            "openai requests must not carry spoofed SDK, browser-access, or unsolicited opencode headers"
        );

        let with_opencode = client_header_rows(false, false, false, Some("ses_abc123"));
        assert_eq!(
            with_opencode,
            vec![
                ("user-agent", client_user_agent().to_string()),
                ("accept", "application/json".to_string()),
                ("x-opencode-session", "ses_abc123".to_string()),
            ]
        );

        let anthropic_plain = client_header_rows(true, false, false, None);
        assert_eq!(anthropic_plain, openai);

        let thinking = client_header_rows(true, true, false, None);
        assert_eq!(
            thinking.last(),
            Some(&(
                "anthropic-beta",
                "interleaved-thinking-2025-05-14".to_string()
            ))
        );

        let pdf = client_header_rows(true, false, true, None);
        assert_eq!(
            pdf.last(),
            Some(&("anthropic-beta", "pdfs-2024-09-25".to_string()))
        );

        let both = client_header_rows(true, true, true, Some("ses_xyz"));
        assert_eq!(
            both,
            vec![
                ("user-agent", client_user_agent().to_string()),
                ("accept", "application/json".to_string()),
                ("x-opencode-session", "ses_xyz".to_string()),
                (
                    "anthropic-beta",
                    "interleaved-thinking-2025-05-14,pdfs-2024-09-25".to_string()
                ),
            ],
            "beta requests merge into one header alongside x-opencode-session"
        );
    }

    #[test]
    fn resolve_opencode_session_id_prefers_explicit_and_falls_back_on_opencode_host() {
        let mut model = test_model(ApiFormat::OpenAiChat);
        assert_eq!(resolve_opencode_session_id(&model), None);

        model.opencode_session_id = Some("session:1".into());
        assert_eq!(
            resolve_opencode_session_id(&model).as_deref(),
            Some("ses_session_1")
        );

        model.opencode_session_id = None;
        model.base_url = "https://opencode.ai/inference/go/openai/v1".into();
        let fallback = resolve_opencode_session_id(&model).expect("opencode fallback");
        assert!(fallback.starts_with("ses_aux_"), "got {fallback}");
    }

    #[test]
    fn client_user_agent_uses_product_version_format() {
        let ua = client_user_agent();
        assert_eq!(ua, format!("PigCode/{}", env!("CARGO_PKG_VERSION")));
    }
}
