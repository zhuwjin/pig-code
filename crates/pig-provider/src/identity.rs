// ---------------- Client identity & protocol headers ----------------

/// The thinking beta Anthropic requires when interleaved thinking is enabled.
const ANTHROPIC_INTERLEAVED_THINKING_BETA: &str = "interleaved-thinking-2025-05-14";

/// The PDF beta required by native document blocks.
const ANTHROPIC_PDF_BETA: &str = "pdfs-2024-09-25";

/// Standard RFC 9110 product User-Agent identifying Pig Code.
pub(crate) const fn client_user_agent() -> &'static str {
    concat!("PigCode/", env!("CARGO_PKG_VERSION"))
}

/// Minimal header rows shared across model API calls, plus functional
/// Anthropic beta headers when requested. Pure so tests can assert the wire
/// shape without issuing requests.
fn client_header_rows(
    anthropic: bool,
    thinking: bool,
    pdf: bool,
) -> Vec<(&'static str, String)> {
    let mut rows = vec![
        ("user-agent", client_user_agent().to_string()),
        ("accept", "application/json".to_string()),
    ];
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
) -> reqwest::RequestBuilder {
    let mut builder = builder;
    for (name, value) in client_header_rows(anthropic, thinking, pdf) {
        builder = builder.header(name, value);
    }
    builder
}

#[cfg(test)]
mod tests {
    use super::{client_header_rows, client_user_agent};

    #[test]
    fn client_header_rows_are_minimal_and_accurate() {
        let openai = client_header_rows(false, false, false);
        assert_eq!(
            openai,
            vec![
                ("user-agent", client_user_agent().to_string()),
                ("accept", "application/json".to_string()),
            ]
        );
        assert!(
            openai
                .iter()
                .all(|(k, _)| !k.starts_with("x-stainless-")
                    && *k != "anthropic-dangerous-direct-browser-access"),
            "openai requests must not carry spoofed SDK or browser-access headers"
        );

        let anthropic_plain = client_header_rows(true, false, false);
        assert_eq!(anthropic_plain, openai);

        let thinking = client_header_rows(true, true, false);
        assert_eq!(
            thinking.last(),
            Some(&("anthropic-beta", "interleaved-thinking-2025-05-14".to_string()))
        );

        let pdf = client_header_rows(true, false, true);
        assert_eq!(
            pdf.last(),
            Some(&("anthropic-beta", "pdfs-2024-09-25".to_string()))
        );

        let both = client_header_rows(true, true, true);
        assert_eq!(
            both.last(),
            Some(&(
                "anthropic-beta",
                "interleaved-thinking-2025-05-14,pdfs-2024-09-25".to_string()
            )),
            "beta requests merge into one header without dropping either"
        );
    }

    #[test]
    fn client_user_agent_uses_product_version_format() {
        let ua = client_user_agent();
        assert_eq!(ua, format!("PigCode/{}", env!("CARGO_PKG_VERSION")));
    }
}
