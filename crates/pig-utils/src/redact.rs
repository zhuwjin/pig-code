//! Secret and credential redaction shared by `pig-core` (local memory writes)
//! and `pig-relay` (server-side defensive sync merge).

use std::sync::OnceLock;

use regex::Regex;

struct SecretMatchers {
    pem: Regex,
    tokens: Vec<Regex>,
    bearer: Regex,
    kv_assignment: Regex,
}

fn secret_matchers() -> &'static SecretMatchers {
    static MATCHERS: OnceLock<SecretMatchers> = OnceLock::new();
    MATCHERS.get_or_init(|| SecretMatchers {
        pem: Regex::new(
            r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
        )
        .expect("pem regex"),
        tokens: vec![
            Regex::new(r"\bsk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{16,}\b").expect("sk regex"),
            Regex::new(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b").expect("gh regex"),
            Regex::new(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b").expect("gh pat regex"),
            Regex::new(r"\bglpat-[A-Za-z0-9_-]{16,}\b").expect("glpat regex"),
            Regex::new(r"\bxox[baprs]-[A-Za-z0-9-]{16,}\b").expect("slack regex"),
            Regex::new(r"\bxai-[A-Za-z0-9_-]{16,}\b").expect("xai regex"),
            Regex::new(r"\bAKIA[0-9A-Z]{16}\b").expect("aws regex"),
            Regex::new(r"\bpig_(?:sess|dev|dc)_[A-Za-z0-9_-]{16,}\b").expect("pig token regex"),
            Regex::new(
                r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b",
            )
            .expect("jwt regex"),
        ],
        bearer: Regex::new(r"(?i)(\bBearer\s+)([A-Za-z0-9._~+/=-]{20,})").expect("bearer regex"),
        kv_assignment: Regex::new(
            r#"(?im)(^[\s>*-]*(?:[A-Z0-9_]*?(?:API_KEY|SECRET_KEY|ACCESS_TOKEN|AUTH_TOKEN|PRIVATE_KEY|PASSWORD|PASSWD|CLIENT_SECRET)|password|passwd|api_key|secret_key|access_token|auth_token|private_key)\s*[:=]\s*["']?)([^\s"'\r\n]{8,})(["']?)"#,
        )
        .expect("kv regex"),
    })
}

fn is_placeholder_secret(val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    lower.starts_with("[redacted")
        || lower.starts_with('<')
        || lower.starts_with("your_")
        || lower.starts_with("example")
        || lower.starts_with("changeme")
        || lower.starts_with("${")
        || lower.starts_with("$env:")
}

/// Redact secrets, tokens, private key blocks, and credential assignments
/// before text is written to disk or synchronized to `pig-relay`.
pub fn redact_memory_secrets(input: &str) -> (String, usize) {
    let m = secret_matchers();
    let mut count = 0usize;

    let step1 = m
        .pem
        .replace_all(input, |caps: &regex::Captures<'_>| {
            count += 1;
            format!("[redacted private key {} chars]", caps[0].chars().count())
        })
        .into_owned();

    let mut current = step1;
    for re in &m.tokens {
        current = re
            .replace_all(&current, |caps: &regex::Captures<'_>| {
                count += 1;
                format!("[redacted {} chars]", caps[0].chars().count())
            })
            .into_owned();
    }

    current = m
        .bearer
        .replace_all(&current, |caps: &regex::Captures<'_>| {
            let token = &caps[2];
            if is_placeholder_secret(token) {
                return caps[0].to_string();
            }
            count += 1;
            format!("{}[redacted {} chars]", &caps[1], token.chars().count())
        })
        .into_owned();

    current = m
        .kv_assignment
        .replace_all(&current, |caps: &regex::Captures<'_>| {
            let value = &caps[2];
            if is_placeholder_secret(value) {
                return caps[0].to_string();
            }
            count += 1;
            format!(
                "{}[redacted {} chars]{}",
                &caps[1],
                value.chars().count(),
                &caps[3]
            )
        })
        .into_owned();

    (current, count)
}
