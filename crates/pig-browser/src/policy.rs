use std::net::IpAddr;
use url::Url;

/// Check whether an IP address is a link-local or cloud instance metadata
/// endpoint (AWS/GCP/Azure/Alibaba IMDS) that must never be reached by a
/// browser tool.
pub fn is_metadata_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let b = v4.octets();
            v4.is_link_local() || b == [100, 100, 100, 200]
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_metadata_ip(&IpAddr::V4(v4));
            }
            let b = v6.octets();
            (b[0] == 0xfe && (b[1] & 0xc0) == 0x80)
                || v6.segments() == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254]
        }
    }
}

pub fn is_metadata_host(host: &str) -> bool {
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if let Ok(ip) = host.parse::<IpAddr>() {
        return is_metadata_ip(&ip);
    }
    matches!(
        host.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata.azure.internal"
            | "metadata.tencentyun.com"
            | "instance-data"
            | "instance-data.ec2.internal"
    )
}

/// Static URL validation for browser navigation:
/// - allows only `http:` and `https:` schemes (rejects `file://`, `chrome://`,
///   `edge://`, `javascript:`, `data:`, `chrome-extension://`, etc.);
/// - rejects embedded credentials (`user:pass@host`);
/// - rejects cloud metadata and link-local hosts.
///
/// Localhost / loopback (`http://localhost:3000`, `http://127.0.0.1:8080`) is
/// intentionally allowed so coding agents can inspect and test local dev servers.
pub fn validate_navigation_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL must not be empty".to_string());
    }
    let url = Url::parse(trimmed).map_err(|error| format!("Invalid URL `{trimmed}`: {error}"))?;
    match url.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(format!(
                "Blocked browser URL scheme `{scheme}:` (only http:// and https:// are allowed)"
            ));
        }
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Blocked browser URL containing embedded credentials".to_string());
    }
    let Some(host) = url.host_str() else {
        return Err("Browser URL is missing a host".to_string());
    };
    if is_metadata_host(host) {
        return Err(format!(
            "Blocked SSRF target: `{host}` is a cloud metadata or link-local endpoint"
        ));
    }
    Ok(url)
}

/// Resolve DNS for `url` and verify none of the resolved addresses point to a
/// link-local or cloud metadata IP.
pub async fn validate_navigation_url_resolved(raw: &str) -> Result<Url, String> {
    let url = validate_navigation_url(raw)?;
    let Some(host) = url.host_str() else {
        return Err("Browser URL is missing a host".to_string());
    };
    let clean_host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = clean_host.parse::<IpAddr>() {
        if is_metadata_ip(&ip) {
            return Err(format!(
                "Blocked SSRF target: `{ip}` is a link-local or cloud metadata address"
            ));
        }
        return Ok(url);
    }
    let port = url.port_or_known_default().unwrap_or(80);
    if let Ok(addrs) = tokio::net::lookup_host((clean_host, port)).await {
        for addr in addrs {
            if is_metadata_ip(&addr.ip()) {
                return Err(format!(
                    "Blocked SSRF target: `{clean_host}` resolved to link-local or cloud metadata address {}",
                    addr.ip()
                ));
            }
        }
    }
    Ok(url)
}

/// Validate the final URL after a page load or redirect. `about:blank` is
/// allowed as an idle resting state; all other URLs must satisfy
/// `validate_navigation_url`.
pub fn validate_post_navigation_url(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "about:blank" {
        return Ok(());
    }
    validate_navigation_url(trimmed).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_public_and_localhost_http_urls() {
        assert!(validate_navigation_url("https://example.com/docs").is_ok());
        assert!(validate_navigation_url("http://localhost:3000/app").is_ok());
        assert!(validate_navigation_url("http://127.0.0.1:8080/health").is_ok());
    }

    #[test]
    fn blocks_dangerous_schemes_credentials_and_metadata_hosts() {
        for blocked in [
            "file:///etc/passwd",
            "chrome://settings",
            "edge://settings",
            "javascript:alert(1)",
            "data:text/html,<h1>hi</h1>",
            "https://user:pass@example.com/",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.100.100.200/latest/meta-data/",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://[fe80::1]/",
            "http://[fd00:ec2::254]/",
        ] {
            assert!(
                validate_navigation_url(blocked).is_err(),
                "{blocked} must be blocked"
            );
        }
    }
}
