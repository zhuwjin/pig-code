//! Embedded localhost HTTP / HTTPS `CONNECT` domain egress proxy for sandboxed
//! model shell commands (`[sandbox] network_mode = "allowlist"`).
//!
//! Security properties:
//! - **Zero TLS MITM / zero CA certs**: HTTPS traffic flows through opaque
//!   `CONNECT host:port` tunnels after host/policy/anti-SSRF validation.
//! - **Per-session authentication**: every request must present a valid
//!   `Proxy-Authorization: Basic <base64(pig:<256-bit-token>)>` header verified
//!   in constant time; missing or wrong credentials receive `407`.
//! - **Anti-SSRF & numeric IPv4 normalization**: resolves decimal/octal/hex/short
//!   IPv4 forms (`0x7f000001`, `127.1`, `0177.0.0.1`, `2130706433`), strips
//!   trailing root dots, rejects IPv6 scope IDs (`%eth0`), blocks `localhost` /
//!   `*.localhost`, and checks canonicalized IPv4/IPv6 addresses against the full
//!   non-public CIDR table (RFC 1918, loopback, link-local / cloud metadata,
//!   CGNAT, ULA, multicast, reserved, IPv4-mapped IPv6 `::ffff:0:0/96`).
//! - **Anti-DNS-rebinding**: resolves via `tokio::net::lookup_host`, validates
//!   every returned `SocketAddr`, and dials the validated `SocketAddr` directly
//!   without re-resolving the hostname.
//! - **Unknown-domain approval**: `UnknownDomainPolicy::Deny` rejects immediately
//!   with `403`; `UnknownDomainPolicy::Prompt` coalesces concurrent requests for
//!   the same normalized domain into one approval prompt and caches session-wide
//!   approvals in memory.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher as _, Hasher as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use pig_protocol::SandboxUnknownDomainPolicy;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, oneshot};
use tokio_util::sync::CancellationToken;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(15);
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CONCURRENT_CONNECTIONS: usize = 64;

static PROXY_SEQ: AtomicU64 = AtomicU64::new(0);

/// Result of an interactive unknown-domain approval request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DomainApprovalOutcome {
    AllowOnce,
    AllowSession,
    Deny,
}

/// Callback invoked when `UnknownDomainPolicy::Prompt` encounters a domain not
/// present in `allowed_domains` or the session allow cache.
pub(crate) trait DomainApprovalHandler: Send + Sync {
    fn approve(
        &self,
        domain: String,
        port: u16,
        method: String,
    ) -> BoxFuture<'static, DomainApprovalOutcome>;
}

/// Normalized target host extracted from a proxy request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NormalizedHost {
    Domain(String),
    Ip(IpAddr),
}

/// Compiled domain allowlist rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DomainRule {
    /// Matches `example.com` only.
    Exact(String),
    /// `*.example.com`: matches `api.example.com` and `a.b.example.com`, NOT `example.com`.
    SubdomainsOnly(String),
    /// `**.example.com`: matches `example.com` AND any subdomain.
    ApexAndSubdomains(String),
}

impl DomainRule {
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("domain rule cannot be empty".to_string());
        }
        if trimmed.contains("://")
            || trimmed.contains('/')
            || trimmed.contains(':')
            || trimmed.contains('@')
            || trimmed.chars().any(char::is_whitespace)
        {
            return Err(format!(
                "invalid domain rule `{trimmed}`: specify a bare domain or wildcard without scheme, port, or path"
            ));
        }

        let (kind, rest) = if let Some(rest) = trimmed.strip_prefix("**.") {
            ("apex_and_sub", rest)
        } else if let Some(rest) = trimmed.strip_prefix("*.") {
            ("sub_only", rest)
        } else if trimmed.contains('*') {
            return Err(format!(
                "invalid wildcard domain rule `{trimmed}`: only leading `*.` or `**.` wildcards are supported"
            ));
        } else {
            ("exact", trimmed)
        };

        if rest.contains('*') {
            return Err(format!(
                "invalid wildcard domain rule `{trimmed}`: wildcards may only appear as a single leading `*.` or `**.`"
            ));
        }

        let NormalizedHost::Domain(domain) = normalize_host(rest)? else {
            return Err(format!(
                "invalid domain rule `{trimmed}`: IP literals are not allowed in domain allowlists"
            ));
        };
        if is_local_hostname(&domain) {
            return Err(format!(
                "invalid domain rule `{trimmed}`: local hostnames cannot be allowlisted"
            ));
        }
        if kind != "exact" && !domain.contains('.') {
            return Err(format!(
                "invalid wildcard domain rule `{trimmed}`: wildcard must include at least one domain label (e.g. `*.example.com`)"
            ));
        }

        Ok(match kind {
            "apex_and_sub" => Self::ApexAndSubdomains(domain),
            "sub_only" => Self::SubdomainsOnly(domain),
            _ => Self::Exact(domain),
        })
    }

    pub(crate) fn matches(&self, normalized_domain: &str) -> bool {
        match self {
            Self::Exact(base) => normalized_domain == base,
            Self::SubdomainsOnly(base) => normalized_domain
                .strip_suffix(base)
                .is_some_and(|prefix| prefix.ends_with('.') && prefix.len() > 1),
            Self::ApexAndSubdomains(base) => {
                normalized_domain == base
                    || normalized_domain
                        .strip_suffix(base)
                        .is_some_and(|prefix| prefix.ends_with('.') && prefix.len() > 1)
            }
        }
    }
}

/// Parse a WHATWG/POSIX numeric IPv4 representation (`0x7f000001`, `2130706433`,
/// `127.1`, `0177.0.0.1`, `0177.1`, etc.) so numeric IP encodings can never
/// sneak past IP checks as "domain names".
fn parse_numeric_ipv4(host: &str) -> Option<Ipv4Addr> {
    if host.is_empty() {
        return None;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    // Every non-empty part must be a valid base-8/10/16 integer.
    let mut values = Vec::with_capacity(parts.len());
    for &part in &parts {
        if part.is_empty() {
            return None;
        }
        let val = if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            u64::from_str_radix(hex, 16).ok()?
        } else if part.len() > 1 && part.starts_with('0') {
            if !part.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
                return None;
            }
            u64::from_str_radix(part, 8).ok()?
        } else {
            if !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse::<u64>().ok()?
        };
        values.push(val);
    }

    let ipv4_u32 = match values.as_slice() {
        [a] => {
            if *a > u32::MAX as u64 {
                return None;
            }
            *a as u32
        }
        [a, b] => {
            if *a > 0xFF || *b > 0x00FF_FFFF {
                return None;
            }
            ((*a as u32) << 24) | (*b as u32)
        }
        [a, b, c] => {
            if *a > 0xFF || *b > 0xFF || *c > 0xFFFF {
                return None;
            }
            ((*a as u32) << 24) | ((*b as u32) << 16) | (*c as u32)
        }
        [a, b, c, d] => {
            if *a > 0xFF || *b > 0xFF || *c > 0xFF || *d > 0xFF {
                return None;
            }
            ((*a as u32) << 24) | ((*b as u32) << 16) | ((*c as u32) << 8) | (*d as u32)
        }
        _ => return None,
    };
    Some(Ipv4Addr::from(ipv4_u32))
}

/// Normalize a host string from an HTTP proxy request or rule into either a
/// canonical `IpAddr` or a lowercase domain name without trailing root dots.
pub(crate) fn normalize_host(raw: &str) -> Result<NormalizedHost, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty target host".to_string());
    }
    if trimmed.bytes().any(|b| {
        b <= 0x20 || b == 0x7F || matches!(b, b'/' | b'\\' | b'?' | b'#' | b'@')
    }) {
        return Err(format!("invalid characters in target host `{trimmed}`"));
    }

    // Handle bracketed IPv6 literals, rejecting zone/scope IDs (`%eth0`).
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        if inner.contains('%') {
            return Err(format!("IPv6 zone/scope IDs are forbidden: `{trimmed}`"));
        }
        let ip: Ipv6Addr = inner
            .parse()
            .map_err(|_| format!("invalid IPv6 literal `{trimmed}`"))?;
        return Ok(NormalizedHost::Ip(IpAddr::V6(ip)));
    }
    if trimmed.contains('[') || trimmed.contains(']') || trimmed.contains('%') {
        return Err(format!("malformed host literal `{trimmed}`"));
    }

    // Bare IPv6 address (e.g. from CONNECT or header normalization).
    if trimmed.contains(':') {
        let ip: Ipv6Addr = trimmed
            .parse()
            .map_err(|_| format!("invalid IPv6 address `{trimmed}`"))?;
        return Ok(NormalizedHost::Ip(IpAddr::V6(ip)));
    }

    let stripped = trimmed.trim_end_matches('.');
    if stripped.is_empty() {
        return Err("host cannot consist solely of dots".to_string());
    }
    let lowered = stripped.to_ascii_lowercase();

    if let Ok(ip) = lowered.parse::<Ipv4Addr>() {
        return Ok(NormalizedHost::Ip(IpAddr::V4(ip)));
    }
    if let Some(ip) = parse_numeric_ipv4(&lowered) {
        return Ok(NormalizedHost::Ip(IpAddr::V4(ip)));
    }

    // Validate DNS labels (RFC 1123 + underscore tolerance for service hosts).
    if lowered.len() > 253 {
        return Err("hostname exceeds 253 characters".to_string());
    }
    for label in lowered.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(format!("invalid hostname label in `{trimmed}`"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(format!("invalid leading/trailing hyphen in `{trimmed}`"));
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(format!("invalid character in hostname `{trimmed}`"));
        }
    }

    Ok(NormalizedHost::Domain(lowered))
}

pub(crate) fn is_local_hostname(normalized_domain: &str) -> bool {
    normalized_domain == "localhost"
        || normalized_domain == "localhost.localdomain"
        || normalized_domain.ends_with(".localhost")
}

/// Returns `true` for any non-public / special-purpose IPv4 or IPv6 address
/// (loopback, RFC 1918 private, link-local / cloud metadata `169.254.0.0/16`,
/// CGNAT `100.64.0.0/10`, documentation/benchmark/reserved, IPv6 ULA/link-local,
/// and IPv4-mapped IPv6 `::ffff:0:0/96` wrapping any of those IPv4 ranges).
pub(crate) fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => is_non_public_ipv4(v4),
        IpAddr::V6(v6) => is_non_public_ipv6(v6),
    }
}

fn is_non_public_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let [a, b, c, _] = o;
    // 0.0.0.0/8 ("this network")
    a == 0
        // 10.0.0.0/8 (RFC 1918)
        || a == 10
        // 100.64.0.0/10 (RFC 6598 CGNAT)
        || (a == 100 && (64..=127).contains(&b))
        // 127.0.0.0/8 (loopback)
        || a == 127
        // 169.254.0.0/16 (link-local & cloud IMDS 169.254.169.254)
        || (a == 169 && b == 254)
        // 172.16.0.0/12 (RFC 1918)
        || (a == 172 && (16..=31).contains(&b))
        // 192.0.0.0/24 (IETF protocol assignments)
        || (a == 192 && b == 0 && c == 0)
        // 192.0.2.0/24 (TEST-NET-1)
        || (a == 192 && b == 0 && c == 2)
        // 192.168.0.0/16 (RFC 1918)
        || (a == 192 && b == 168)
        // 198.18.0.0/15 (benchmarking)
        || (a == 198 && (b == 18 || b == 19))
        // 198.51.100.0/24 (TEST-NET-2)
        || (a == 198 && b == 51 && c == 100)
        // 203.0.113.0/24 (TEST-NET-3)
        || (a == 203 && b == 0 && c == 113)
        // 224.0.0.0/4 (multicast) & 240.0.0.0/4 (reserved + 255.255.255.255 broadcast)
        || a >= 224
}

fn is_non_public_ipv6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    // Unspecified `::` and loopback `::1`
    ip.is_unspecified()
        || ip.is_loopback()
        // Multicast `ff00::/8`
        || (seg[0] & 0xFF00) == 0xFF00
        // Unique Local Address `fc00::/7`
        || (seg[0] & 0xFE00) == 0xFC00
        // Link-local `fe80::/10`
        || (seg[0] & 0xFFC0) == 0xFE80
        // Site-local deprecated `fec0::/10`
        || (seg[0] & 0xFFC0) == 0xFEC0
        // Discard-only `100::/64`
        || (seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0)
        // Documentation `2001:db8::/32`
        || (seg[0] == 0x2001 && seg[1] == 0x0DB8)
        // Well-known NAT64 `64:ff9b::/96` & local NAT64 `64:ff9b:1::/48`
        || (seg[0] == 0x0064 && seg[1] == 0xFF9B && ((seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0) || seg[2] == 1))
        // IPv4-compatible deprecated `::/96`
        || (seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0)
}

#[derive(Clone, Debug)]
struct PolicySnapshot {
    rules: Vec<DomainRule>,
    unknown_policy: SandboxUnknownDomainPolicy,
}

impl PolicySnapshot {
    fn from_config(allowed_domains: &[String], unknown_policy: SandboxUnknownDomainPolicy) -> Self {
        let mut rules = Vec::new();
        for entry in allowed_domains {
            match DomainRule::parse(entry) {
                Ok(rule) => rules.push(rule),
                Err(error) => {
                    tracing::warn!(domain = %entry, %error, "ignoring invalid sandbox domain allowlist entry");
                }
            }
        }
        Self {
            rules,
            unknown_policy,
        }
    }

    fn matches(&self, domain: &str) -> bool {
        self.rules.iter().any(|rule| rule.matches(domain))
    }
}

/// Optional test-only DNS override so integration tests can verify end-to-end
/// HTTP and HTTPS `CONNECT` forwarding against a local loopback mock upstream
/// while keeping real anti-SSRF enforcement active for all non-overridden hosts.
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct TestResolverOverride {
    pub(crate) map: HashMap<String, SocketAddr>,
}

/// Shared per-session domain allowlist & unknown-domain approval gate used by
/// both the embedded HTTP/CONNECT proxy (`ExecCommand`) and built-in network
/// tools (`FetchURL`, `Browser`). Sharing one gate ensures session-wide
/// approvals (`ApprovedForSession`) and concurrent approval coalescing apply
/// consistently across every outbound network path in the session.
pub(crate) struct DomainPolicyGate {
    policy: RwLock<PolicySnapshot>,
    session_allowed: RwLock<HashSet<String>>,
    in_flight_approvals: Mutex<HashMap<String, Vec<oneshot::Sender<DomainApprovalOutcome>>>>,
    approver: RwLock<Option<Arc<dyn DomainApprovalHandler>>>,
}

impl Default for DomainPolicyGate {
    fn default() -> Self {
        Self::new(&[], SandboxUnknownDomainPolicy::Deny, None)
    }
}

impl DomainPolicyGate {
    pub(crate) fn new(
        allowed_domains: &[String],
        unknown_policy: SandboxUnknownDomainPolicy,
        approver: Option<Arc<dyn DomainApprovalHandler>>,
    ) -> Self {
        Self {
            policy: RwLock::new(PolicySnapshot::from_config(allowed_domains, unknown_policy)),
            session_allowed: RwLock::new(HashSet::new()),
            in_flight_approvals: Mutex::new(HashMap::new()),
            approver: RwLock::new(approver),
        }
    }

    pub(crate) fn update_policy(
        &self,
        allowed_domains: &[String],
        unknown_policy: SandboxUnknownDomainPolicy,
    ) {
        let mut guard = self
            .policy
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = PolicySnapshot::from_config(allowed_domains, unknown_policy);
    }

    pub(crate) fn set_approver(&self, approver: Option<Arc<dyn DomainApprovalHandler>>) {
        *self
            .approver
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = approver;
    }

    pub(crate) async fn check_domain_policy(
        &self,
        domain: &str,
        port: u16,
        method: &str,
    ) -> Result<(), &'static str> {
        if is_local_hostname(domain) {
            return Err("local hostnames are forbidden");
        }
        let unknown_policy = {
            let policy = self
                .policy
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if policy.matches(domain) {
                return Ok(());
            }
            policy.unknown_policy
        };
        {
            let allowed = self
                .session_allowed
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if allowed.contains(domain) {
                return Ok(());
            }
        }
        match unknown_policy {
            SandboxUnknownDomainPolicy::Deny => Err("domain is not in sandbox allowed_domains"),
            SandboxUnknownDomainPolicy::Prompt => {
                let outcome = self.request_coalesced_approval(domain, port, method).await;
                match outcome {
                    DomainApprovalOutcome::AllowOnce | DomainApprovalOutcome::AllowSession => Ok(()),
                    DomainApprovalOutcome::Deny => Err("domain access denied by user"),
                }
            }
        }
    }

    async fn request_coalesced_approval(
        &self,
        domain: &str,
        port: u16,
        method: &str,
    ) -> DomainApprovalOutcome {
        let approver = self
            .approver
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let Some(approver) = approver else {
            return DomainApprovalOutcome::Deny;
        };

        let (waiter_rx, is_leader) = {
            let mut in_flight = self
                .in_flight_approvals
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Re-check session cache under the lock in case a preceding leader just finished.
            if self
                .session_allowed
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains(domain)
            {
                return DomainApprovalOutcome::AllowSession;
            }
            if let Some(waiters) = in_flight.get_mut(domain) {
                let (tx, rx) = oneshot::channel();
                waiters.push(tx);
                (Some(rx), false)
            } else {
                in_flight.insert(domain.to_string(), Vec::new());
                (None, true)
            }
        };

        if !is_leader {
            return match waiter_rx {
                Some(rx) => rx.await.unwrap_or(DomainApprovalOutcome::Deny),
                None => DomainApprovalOutcome::Deny,
            };
        }

        let outcome = approver
            .approve(domain.to_string(), port, method.to_string())
            .await;

        if outcome == DomainApprovalOutcome::AllowSession {
            self.session_allowed
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(domain.to_string());
        }

        let waiters = self
            .in_flight_approvals
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(domain)
            .unwrap_or_default();
        for tx in waiters {
            let _ = tx.send(outcome);
        }
        outcome
    }

    /// Validate a URL from built-in tools (`FetchURL`, `Browser`) against the
    /// active domain allowlist, anti-SSRF IP/localhost rules, and unknown-domain
    /// policy (including interactive approval + session remember).
    pub(crate) async fn check_outbound_url(&self, raw_url: &str, method: &str) -> Result<(), String> {
        self.check_outbound_url_inner(raw_url, method, true).await
    }

    #[cfg(test)]
    pub(crate) async fn check_outbound_url_no_dns(
        &self,
        raw_url: &str,
        method: &str,
    ) -> Result<(), String> {
        self.check_outbound_url_inner(raw_url, method, false).await
    }

    async fn check_outbound_url_inner(
        &self,
        raw_url: &str,
        method: &str,
        check_dns: bool,
    ) -> Result<(), String> {
        let parsed = reqwest::Url::parse(raw_url)
            .map_err(|e| format!("Invalid URL for sandbox domain allowlist check: {e}"))?;
        match parsed.scheme() {
            "http" | "https" => {}
            scheme => {
                return Err(format!(
                    "Sandbox domain allowlist only permits http/https URLs (got `{scheme}:`)"
                ));
            }
        }
        let raw_host = parsed
            .host_str()
            .ok_or_else(|| "URL is missing a host".to_string())?;
        let port = parsed.port_or_known_default().unwrap_or(80);
        let normalized = normalize_host(raw_host)?;
        let domain = match normalized {
            NormalizedHost::Ip(ip) => {
                if is_non_public_ip(ip) {
                    return Err(format!(
                        "Blocked by sandbox domain allowlist: direct access to non-public IP `{ip}` is forbidden"
                    ));
                }
                return Err(format!(
                    "Blocked by sandbox domain allowlist: direct IP connections (`{ip}`) are forbidden"
                ));
            }
            NormalizedHost::Domain(domain) => domain,
        };
        self.check_domain_policy(&domain, port, method)
            .await
            .map_err(|reason| format!("Blocked by sandbox domain allowlist (`{domain}`): {reason}"))?;

        if check_dns
            && let Ok(addrs) = tokio::net::lookup_host((domain.as_str(), port)).await
        {
            for addr in addrs {
                if is_non_public_ip(addr.ip()) {
                    return Err(format!(
                        "Blocked by sandbox domain allowlist: `{domain}` resolved to non-public IP {}",
                        addr.ip()
                    ));
                }
            }
        }
        Ok(())
    }
}

struct ProxyState {
    expected_auth_header: Vec<u8>,
    gate: Arc<DomainPolicyGate>,
    connections: Arc<Semaphore>,
    #[cfg(test)]
    test_resolver: Option<TestResolverOverride>,
}

impl ProxyState {
    fn verify_proxy_auth(&self, raw_header_value: Option<&str>) -> bool {
        let Some(value) = raw_header_value else {
            return false;
        };
        constant_time_eq(value.trim().as_bytes(), &self.expected_auth_header)
    }

    async fn check_domain_policy(
        &self,
        domain: &str,
        port: u16,
        method: &str,
    ) -> Result<(), &'static str> {
        self.gate.check_domain_policy(domain, port, method).await
    }

    async fn resolve_and_validate(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        #[cfg(test)]
        if let Some(override_map) = &self.test_resolver
            && let Some(&addr) = override_map.map.get(host)
        {
            return Ok(vec![addr]);
        }

        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| format!("DNS resolution failed for `{host}`: {e}"))?
            .collect();
        if addrs.is_empty() {
            return Err(format!("DNS resolution returned no addresses for `{host}`"));
        }
        for addr in &addrs {
            if is_non_public_ip(addr.ip()) {
                return Err(format!(
                    "blocked non-public destination IP {} resolved for `{host}`",
                    addr.ip()
                ));
            }
        }
        Ok(addrs)
    }
}

/// Running handle to a session-scoped embedded domain proxy.
///
/// Dropping this handle cancels the background listener tasks and cleans up any
/// Linux Unix domain socket path created for `bwrap` bridging.
pub(crate) struct DomainProxyHandle {
    port: u16,
    #[cfg(test)]
    token: String,
    proxy_url: String,
    #[cfg(target_os = "linux")]
    unix_socket: Option<PathBuf>,
    state: Arc<ProxyState>,
    cancel: CancellationToken,
}

impl std::fmt::Debug for DomainProxyHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DomainProxyHandle")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Drop for DomainProxyHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
        #[cfg(target_os = "linux")]
        if let Some(path) = &self.unix_socket {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl DomainProxyHandle {
    /// Start a new localhost proxy backed by a shared session [`DomainPolicyGate`].
    pub(crate) fn start_with_gate(gate: Arc<DomainPolicyGate>) -> std::io::Result<Arc<Self>> {
        Self::start_inner(
            gate,
            #[cfg(test)]
            None,
        )
    }

    #[cfg(test)]
    pub(crate) fn start_with_test_resolver(
        allowed_domains: &[String],
        unknown_policy: SandboxUnknownDomainPolicy,
        approver: Option<Arc<dyn DomainApprovalHandler>>,
        test_resolver: Option<TestResolverOverride>,
    ) -> std::io::Result<Arc<Self>> {
        let gate = Arc::new(DomainPolicyGate::new(
            allowed_domains,
            unknown_policy,
            approver,
        ));
        Self::start_inner(gate, test_resolver)
    }

    fn start_inner(
        gate: Arc<DomainPolicyGate>,
        #[cfg(test)] test_resolver: Option<TestResolverOverride>,
    ) -> std::io::Result<Arc<Self>> {
        let rt = tokio::runtime::Handle::try_current().map_err(|_| {
            std::io::Error::other("embedded sandbox domain proxy requires an active Tokio runtime")
        })?;

        let std_listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        std_listener.set_nonblocking(true)?;
        let port = std_listener.local_addr()?.port();

        let token = generate_session_token();
        let basic_raw = format!("pig:{token}");
        let expected_auth = format!("Basic {}", base64_encode(basic_raw.as_bytes()));
        let proxy_url = format!("http://pig:{token}@127.0.0.1:{port}");

        let state = Arc::new(ProxyState {
            expected_auth_header: expected_auth.into_bytes(),
            gate,
            connections: Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS)),
            #[cfg(test)]
            test_resolver,
        });

        let cancel = CancellationToken::new();

        // Spawn TCP accept loop on the Tokio runtime.
        let _guard = rt.enter();
        let tcp_listener = TcpListener::from_std(std_listener)?;
        let tcp_state = state.clone();
        let tcp_cancel = cancel.clone();
        rt.spawn(async move {
            loop {
                tokio::select! {
                    _ = tcp_cancel.cancelled() => break,
                    accepted = tcp_listener.accept() => {
                        match accepted {
                            Ok((stream, _peer)) => {
                                let state = tcp_state.clone();
                                tokio::spawn(async move {
                                    handle_stream(stream, state).await;
                                });
                            }
                            Err(error) => {
                                tracing::debug!(%error, "sandbox proxy TCP accept error");
                                tokio::time::sleep(Duration::from_millis(50)).await;
                            }
                        }
                    }
                }
            }
        });

        // On Linux, also listen on a session-private Unix Domain Socket (`0600`)
        // so `bwrap --unshare-net` can bridge traffic through `pig-linux-sandbox`
        // without needing `slirp4netns` or opening host network namespaces.
        #[cfg(target_os = "linux")]
        let unix_socket = {
            use std::os::unix::fs::PermissionsExt as _;
            let seq = PROXY_SEQ.fetch_add(1, Ordering::Relaxed);
            let sock_path = std::env::temp_dir().join(format!(
                "pig-proxy-{}-{seq}.sock",
                std::process::id(),
            ));
            let _ = std::fs::remove_file(&sock_path);
            match tokio::net::UnixListener::bind(&sock_path) {
                Ok(unix_listener) => {
                    let _ = std::fs::set_permissions(
                        &sock_path,
                        std::fs::Permissions::from_mode(0o600),
                    );
                    let unix_state = state.clone();
                    let unix_cancel = cancel.clone();
                    rt.spawn(async move {
                        loop {
                            tokio::select! {
                                _ = unix_cancel.cancelled() => break,
                                accepted = unix_listener.accept() => {
                                    match accepted {
                                        Ok((stream, _addr)) => {
                                            let state = unix_state.clone();
                                            tokio::spawn(async move {
                                                handle_stream(stream, state).await;
                                            });
                                        }
                                        Err(error) => {
                                            tracing::debug!(%error, "sandbox proxy UDS accept error");
                                            tokio::time::sleep(Duration::from_millis(50)).await;
                                        }
                                    }
                                }
                            }
                        }
                    });
                    Some(sock_path)
                }
                Err(error) => {
                    tracing::warn!(%error, path = %sock_path.display(), "failed to bind Linux sandbox proxy UDS");
                    None
                }
            }
        };

        Ok(Arc::new(Self {
            port,
            #[cfg(test)]
            token,
            proxy_url,
            #[cfg(target_os = "linux")]
            unix_socket,
            state,
            cancel,
        }))
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    #[cfg(test)]
    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    pub(crate) fn proxy_url(&self) -> &str {
        &self.proxy_url
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn unix_socket(&self) -> Option<&std::path::Path> {
        self.unix_socket.as_deref()
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn unix_socket(&self) -> Option<&std::path::Path> {
        None
    }

    /// Refresh allowlist rules and unknown-domain policy on config save.
    pub(crate) fn update_policy(
        &self,
        allowed_domains: &[String],
        unknown_policy: SandboxUnknownDomainPolicy,
    ) {
        self.state.gate.update_policy(allowed_domains, unknown_policy);
    }

    /// Standard proxy environment variables to inject into sandboxed children.
    /// Sets `NO_PROXY=` empty so default bypass lists cannot skip the proxy.
    pub(crate) fn env_vars(&self) -> Vec<(String, String)> {
        proxy_env_vars_for_url(&self.proxy_url)
    }
}

pub(crate) fn proxy_env_vars_for_url(proxy_url: &str) -> Vec<(String, String)> {
    vec![
        ("HTTP_PROXY".to_string(), proxy_url.to_string()),
        ("HTTPS_PROXY".to_string(), proxy_url.to_string()),
        ("ALL_PROXY".to_string(), proxy_url.to_string()),
        ("http_proxy".to_string(), proxy_url.to_string()),
        ("https_proxy".to_string(), proxy_url.to_string()),
        ("all_proxy".to_string(), proxy_url.to_string()),
        ("NO_PROXY".to_string(), String::new()),
        ("no_proxy".to_string(), String::new()),
    ]
}

async fn handle_stream<S>(mut client: S, state: Arc<ProxyState>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let Ok(_permit) = state.connections.clone().try_acquire_owned() else {
        let _ = write_error_response(&mut client, 503, "Service Unavailable", "proxy connection limit reached").await;
        return;
    };

    let (header_bytes, leftover) = match read_http_head(&mut client).await {
        Ok(Some(res)) => res,
        Ok(None) => return,
        Err(ReadHeadError::TooLarge) => {
            let _ = write_error_response(&mut client, 431, "Request Header Fields Too Large", "headers exceed limit").await;
            return;
        }
        Err(ReadHeadError::Timeout) => {
            let _ = write_error_response(&mut client, 408, "Request Timeout", "timed out reading proxy request").await;
            return;
        }
        Err(ReadHeadError::Io) => return,
    };

    let Ok(head_text) = std::str::from_utf8(&header_bytes) else {
        let _ = write_error_response(&mut client, 400, "Bad Request", "non-UTF-8 HTTP request head").await;
        return;
    };
    let mut lines = head_text.split("\r\n");
    let Some(request_line) = lines.next() else {
        let _ = write_error_response(&mut client, 400, "Bad Request", "empty request line").await;
        return;
    };
    let mut req_parts = request_line.split_whitespace();
    let (Some(method), Some(target), Some(version)) =
        (req_parts.next(), req_parts.next(), req_parts.next())
    else {
        let _ = write_error_response(&mut client, 400, "Bad Request", "malformed HTTP request line").await;
        return;
    };
    if !version.starts_with("HTTP/1.") {
        let _ = write_error_response(&mut client, 505, "HTTP Version Not Supported", "only HTTP/1.x is supported").await;
        return;
    }

    let mut headers: Vec<(String, String)> = Vec::new();
    let mut proxy_auth: Option<String> = None;
    let mut host_header: Option<String> = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((name, val)) = line.split_once(':') else {
            let _ = write_error_response(&mut client, 400, "Bad Request", "malformed HTTP header").await;
            return;
        };
        let name_trimmed = name.trim();
        let val_trimmed = val.trim();
        if name_trimmed.eq_ignore_ascii_case("proxy-authorization") {
            proxy_auth = Some(val_trimmed.to_string());
            continue;
        }
        if name_trimmed.eq_ignore_ascii_case("proxy-connection") {
            continue;
        }
        if name_trimmed.eq_ignore_ascii_case("host") {
            host_header = Some(val_trimmed.to_string());
        }
        headers.push((name_trimmed.to_string(), val_trimmed.to_string()));
    }

    if !state.verify_proxy_auth(proxy_auth.as_deref()) {
        let resp = b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"pig-sandbox\"\r\nContent-Length: 29\r\nConnection: close\r\n\r\nProxy authentication required";
        let _ = client.write_all(resp).await;
        let _ = client.shutdown().await;
        return;
    }

    if method.eq_ignore_ascii_case("CONNECT") {
        let (raw_host, port) = match parse_authority(target, None) {
            Ok(parsed) => parsed,
            Err(reason) => {
                let _ = write_error_response(&mut client, 400, "Bad Request", &reason).await;
                return;
            }
        };
        let normalized = match normalize_host(&raw_host) {
            Ok(h) => h,
            Err(reason) => {
                let _ = write_error_response(&mut client, 403, "Forbidden", &reason).await;
                return;
            }
        };
        let domain = match normalized {
            NormalizedHost::Ip(ip) => {
                let reason = if is_non_public_ip(ip) {
                    "direct access to non-public IP addresses is forbidden"
                } else {
                    "direct IP connections are forbidden in domain allowlist mode"
                };
                let _ = write_error_response(&mut client, 403, "Forbidden", reason).await;
                return;
            }
            NormalizedHost::Domain(d) => d,
        };
        if let Err(reason) = state.check_domain_policy(&domain, port, "CONNECT").await {
            let _ = write_error_response(&mut client, 403, "Forbidden", reason).await;
            return;
        }
        let addrs = match state.resolve_and_validate(&domain, port).await {
            Ok(addrs) => addrs,
            Err(reason) => {
                let _ = write_error_response(&mut client, 403, "Forbidden", &reason).await;
                return;
            }
        };
        let mut upstream = match connect_validated(&addrs).await {
            Ok(stream) => stream,
            Err(reason) => {
                let _ = write_error_response(&mut client, 502, "Bad Gateway", &reason).await;
                return;
            }
        };
        if client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .is_err()
        {
            return;
        }
        if !leftover.is_empty() && upstream.write_all(&leftover).await.is_err() {
            return;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        return;
    }

    // Plain HTTP forward request (`GET http://host[:port]/path HTTP/1.1`).
    let (raw_host, port, origin_target) = match parse_http_target(target, host_header.as_deref()) {
        Ok(parsed) => parsed,
        Err(reason) => {
            let _ = write_error_response(&mut client, 400, "Bad Request", &reason).await;
            return;
        }
    };
    let normalized = match normalize_host(&raw_host) {
        Ok(h) => h,
        Err(reason) => {
            let _ = write_error_response(&mut client, 403, "Forbidden", &reason).await;
            return;
        }
    };
    let domain = match normalized {
        NormalizedHost::Ip(ip) => {
            let reason = if is_non_public_ip(ip) {
                "direct access to non-public IP addresses is forbidden"
            } else {
                "direct IP connections are forbidden in domain allowlist mode"
            };
            let _ = write_error_response(&mut client, 403, "Forbidden", reason).await;
            return;
        }
        NormalizedHost::Domain(d) => d,
    };
    if let Err(reason) = state.check_domain_policy(&domain, port, method).await {
        let _ = write_error_response(&mut client, 403, "Forbidden", reason).await;
        return;
    }
    let addrs = match state.resolve_and_validate(&domain, port).await {
        Ok(addrs) => addrs,
        Err(reason) => {
            let _ = write_error_response(&mut client, 403, "Forbidden", &reason).await;
            return;
        }
    };
    let mut upstream = match connect_validated(&addrs).await {
        Ok(stream) => stream,
        Err(reason) => {
            let _ = write_error_response(&mut client, 502, "Bad Gateway", &reason).await;
            return;
        }
    };

    // Rebuild origin-form HTTP/1.1 request, stripping hop-by-hop proxy headers.
    let mut outgoing = format!("{method} {origin_target} HTTP/1.1\r\n");
    let mut saw_host = false;
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    for (name, val) in &headers {
        if name.eq_ignore_ascii_case("connection") {
            continue;
        }
        if name.eq_ignore_ascii_case("host") {
            saw_host = true;
        }
        if name.eq_ignore_ascii_case("content-length") {
            content_length = val.parse::<usize>().ok();
        }
        if name.eq_ignore_ascii_case("transfer-encoding")
            && val.to_ascii_lowercase().contains("chunked")
        {
            is_chunked = true;
        }
        outgoing.push_str(name);
        outgoing.push_str(": ");
        outgoing.push_str(val);
        outgoing.push_str("\r\n");
    }
    if !saw_host {
        if port == 80 {
            outgoing.push_str(&format!("Host: {domain}\r\n"));
        } else {
            outgoing.push_str(&format!("Host: {domain}:{port}\r\n"));
        }
    }
    outgoing.push_str("Connection: close\r\n\r\n");

    if upstream.write_all(outgoing.as_bytes()).await.is_err() {
        return;
    }

    // Forward any request body bytes before streaming the upstream response.
    if is_chunked {
        if !leftover.is_empty() && upstream.write_all(&leftover).await.is_err() {
            return;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        return;
    }

    if let Some(len) = content_length {
        let from_leftover = leftover.len().min(len);
        if from_leftover > 0 && upstream.write_all(&leftover[..from_leftover]).await.is_err() {
            return;
        }
        let remaining = len - from_leftover;
        if remaining > 0 {
            let mut limited = (&mut client).take(remaining as u64);
            if tokio::io::copy(&mut limited, &mut upstream).await.is_err() {
                return;
            }
        }
    }

    let _ = tokio::io::copy(&mut upstream, &mut client).await;
    let _ = client.shutdown().await;
}

async fn connect_validated(addrs: &[SocketAddr]) -> Result<TcpStream, String> {
    let mut last_err = None;
    for &addr in addrs {
        match tokio::time::timeout(UPSTREAM_CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(err)) => last_err = Some(err.to_string()),
            Err(_) => last_err = Some("upstream connect timed out".to_string()),
        }
    }
    Err(format!(
        "failed to connect to upstream: {}",
        last_err.unwrap_or_else(|| "no reachable address".to_string())
    ))
}

enum ReadHeadError {
    TooLarge,
    Timeout,
    Io,
}

async fn read_http_head<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<Option<(Vec<u8>, Vec<u8>)>, ReadHeadError> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    let deadline = tokio::time::Instant::now() + HEADER_READ_TIMEOUT;
    loop {
        if let Some(pos) = find_header_end(&buf) {
            let leftover = buf.split_off(pos + 4);
            buf.truncate(pos);
            return Ok(Some((buf, leftover)));
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(ReadHeadError::TooLarge);
        }
        let read = tokio::time::timeout_at(deadline, stream.read(&mut chunk))
            .await
            .map_err(|_| ReadHeadError::Timeout)?
            .map_err(|_| ReadHeadError::Io)?;
        if read == 0 {
            return if buf.is_empty() {
                Ok(None)
            } else {
                Err(ReadHeadError::Io)
            };
        }
        buf.extend_from_slice(&chunk[..read]);
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn write_error_response<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: u16,
    reason: &str,
    body: &str,
) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.shutdown().await
}

fn parse_authority(authority: &str, default_port: Option<u16>) -> Result<(String, u16), String> {
    let authority = authority.trim();
    if authority.is_empty() {
        return Err("empty authority".to_string());
    }
    if authority.contains('@') {
        return Err("userinfo in proxy authority is forbidden".to_string());
    }
    if authority.starts_with('[') {
        let Some(end_bracket) = authority.find(']') else {
            return Err("unclosed IPv6 bracket in authority".to_string());
        };
        let host = &authority[..=end_bracket];
        let rest = &authority[end_bracket + 1..];
        let port = if rest.is_empty() {
            default_port.ok_or_else(|| "CONNECT target requires an explicit port".to_string())?
        } else if let Some(port_str) = rest.strip_prefix(':') {
            parse_port(port_str)?
        } else {
            return Err("invalid characters after IPv6 bracket".to_string());
        };
        return Ok((host.to_string(), port));
    }

    match authority.rsplit_once(':') {
        Some((host, port_str)) if !host.contains(':') => {
            let port = parse_port(port_str)?;
            Ok((host.to_string(), port))
        }
        _ => {
            let port = default_port
                .ok_or_else(|| "CONNECT target requires an explicit port".to_string())?;
            Ok((authority.to_string(), port))
        }
    }
}

fn parse_port(raw: &str) -> Result<u16, String> {
    let port: u16 = raw
        .parse()
        .map_err(|_| format!("invalid port `{raw}`"))?;
    if port == 0 {
        return Err("port 0 is not allowed".to_string());
    }
    Ok(port)
}

fn parse_http_target(
    target: &str,
    host_header: Option<&str>,
) -> Result<(String, u16, String), String> {
    if let Some(rest) = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("HTTP://"))
    {
        let (authority, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => match rest.find('?') {
                Some(idx) => (&rest[..idx], &rest[idx..]),
                None => (rest, "/"),
            },
        };
        let (host, port) = parse_authority(authority, Some(80))?;
        let origin_path = if path.starts_with('?') {
            format!("/{path}")
        } else {
            path.to_string()
        };
        return Ok((host, port, origin_path));
    }
    if target.starts_with("https://") || target.starts_with("HTTPS://") {
        return Err("HTTPS requests through the proxy must use HTTP CONNECT".to_string());
    }
    if target.starts_with('/') {
        let host_hdr = host_header.ok_or_else(|| "missing Host header".to_string())?;
        let (host, port) = parse_authority(host_hdr, Some(80))?;
        return Ok((host, port, target.to_string()));
    }
    Err(format!("unsupported HTTP proxy target `{target}`"))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn generate_session_token() -> String {
    let mut hasher = Sha256::new();
    // Mix four independent OS-seeded RandomState hashes (256 bits of CSPRNG
    // entropy from Rust's stdlib HashMap hasher) plus process/time/seq state.
    for i in 0u64..4 {
        let state = std::collections::hash_map::RandomState::new();
        let mut h = state.build_hasher();
        h.write_u64(i);
        hasher.update(h.finish().to_le_bytes());
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(PROXY_SEQ.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    #[cfg(unix)]
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        use std::io::Read as _;
        let mut bytes = [0u8; 32];
        if file.read_exact(&mut bytes).is_ok() {
            hasher.update(bytes);
        }
    }
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn host_normalization_disambiguates_numeric_ipv4_ipv6_and_root_dots() {
        assert_eq!(
            normalize_host("GitHub.COM.").unwrap(),
            NormalizedHost::Domain("github.com".to_string())
        );
        assert_eq!(
            normalize_host("127.0.0.1").unwrap(),
            NormalizedHost::Ip(IpAddr::V4(Ipv4Addr::LOCALHOST))
        );
        // Numeric IPv4 variants must all resolve to IpAddr, never Domain.
        for encoded in ["0x7f000001", "2130706433", "127.1", "0177.0.0.1", "0177.1"] {
            assert_eq!(
                normalize_host(encoded).unwrap(),
                NormalizedHost::Ip(IpAddr::V4(Ipv4Addr::LOCALHOST)),
                "numeric IPv4 `{encoded}` must normalize to 127.0.0.1"
            );
        }
        // IPv6 brackets and mapped addresses.
        assert_eq!(
            normalize_host("[::1]").unwrap(),
            NormalizedHost::Ip(IpAddr::V6(Ipv6Addr::LOCALHOST))
        );
        assert_eq!(
            normalize_host("[::ffff:127.0.0.1]").unwrap(),
            NormalizedHost::Ip(IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()))
        );
        // IPv6 scope IDs must be rejected.
        assert!(normalize_host("[fe80::1%eth0]").is_err());
        assert!(normalize_host("[fe80::1%25eth0]").is_err());
    }

    #[test]
    fn anti_ssrf_blocks_all_non_public_ipv4_ipv6_and_mapped_ranges() {
        let blocked = [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "100.127.255.254",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
        ];
        for ip_str in blocked {
            let ip: IpAddr = ip_str.parse().unwrap();
            assert!(is_non_public_ip(ip), "{ip_str} must be classified as non-public");
        }

        let public = ["1.1.1.1", "8.8.8.8", "140.82.121.4", "2606:4700:4700::1111"];
        for ip_str in public {
            let ip: IpAddr = ip_str.parse().unwrap();
            assert!(!is_non_public_ip(ip), "{ip_str} must be classified as public");
        }
    }

    #[test]
    fn domain_rule_matching_respects_exact_single_and_apex_wildcards() {
        let exact = DomainRule::parse("GitHub.com.").unwrap();
        assert!(exact.matches("github.com"));
        assert!(!exact.matches("api.github.com"));

        let sub = DomainRule::parse("*.github.com").unwrap();
        assert!(!sub.matches("github.com"));
        assert!(sub.matches("api.github.com"));
        assert!(sub.matches("raw.objects.github.com"));
        assert!(!sub.matches("evilgithub.com"));

        let apex_and_sub = DomainRule::parse("**.github.com").unwrap();
        assert!(apex_and_sub.matches("github.com"));
        assert!(apex_and_sub.matches("api.github.com"));
        assert!(!apex_and_sub.matches("evilgithub.com"));

        for invalid in [
            "",
            "*",
            "**",
            "*.",
            "*.com",
            "a*b.com",
            "127.0.0.1",
            "localhost",
            "https://github.com",
            "github.com:443",
        ] {
            assert!(DomainRule::parse(invalid).is_err(), "`{invalid}` should fail validation");
        }
    }

    async fn send_proxy_request(port: u16, raw: &[u8]) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .expect("connect proxy");
        stream.write_all(raw).await.expect("write request");
        let _ = stream.shutdown().await;
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.expect("read response");
        String::from_utf8_lossy(&response).into_owned()
    }

    async fn start_mock_http_upstream(body: &'static str) -> SocketAddr {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        addr
    }

    async fn start_mock_echo_upstream() -> SocketAddr {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    if let Ok(n) = sock.read(&mut buf).await {
                        let _ = sock.write_all(&buf[..n]).await;
                    }
                    let _ = sock.shutdown().await;
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn proxy_enforces_auth_ssrf_http_and_connect_allowlist() {
        let http_upstream = start_mock_http_upstream("hello-upstream").await;
        let echo_upstream = start_mock_echo_upstream().await;
        let mut map = HashMap::new();
        map.insert("api.example.test".to_string(), http_upstream);
        map.insert("tunnel.example.test".to_string(), echo_upstream);

        let proxy = DomainProxyHandle::start_with_test_resolver(
            &["*.example.test".to_string()],
            SandboxUnknownDomainPolicy::Deny,
            None,
            Some(TestResolverOverride { map }),
        )
        .expect("start proxy");

        let auth = format!(
            "Basic {}",
            base64_encode(format!("pig:{}", proxy.token()).as_bytes())
        );

        // 1. Missing and wrong Proxy-Authorization both return 407.
        let unauth = send_proxy_request(
            proxy.port(),
            b"GET http://api.example.test/ping HTTP/1.1\r\nHost: api.example.test\r\n\r\n",
        )
        .await;
        assert!(unauth.starts_with("HTTP/1.1 407"), "expected 407, got: {unauth}");

        let bad_auth = send_proxy_request(
            proxy.port(),
            b"GET http://api.example.test/ping HTTP/1.1\r\nHost: api.example.test\r\nProxy-Authorization: Basic d3Jvbmc6dG9rZW4=\r\n\r\n",
        )
        .await;
        assert!(bad_auth.starts_with("HTTP/1.1 407"), "expected 407, got: {bad_auth}");

        // 2. Allowed plain HTTP request succeeds and reaches mock upstream.
        let ok_http = send_proxy_request(
            proxy.port(),
            format!(
                "GET http://api.example.test/ping HTTP/1.1\r\nHost: api.example.test\r\nProxy-Authorization: {auth}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await;
        assert!(ok_http.starts_with("HTTP/1.1 200 OK"), "got: {ok_http}");
        assert!(ok_http.ends_with("hello-upstream"), "got: {ok_http}");

        // 3. Allowed CONNECT tunnel establishes 200 and relays raw bytes cleanly.
        {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port()))
                .await
                .unwrap();
            let req = format!(
                "CONNECT tunnel.example.test:443 HTTP/1.1\r\nHost: tunnel.example.test:443\r\nProxy-Authorization: {auth}\r\n\r\n"
            );
            stream.write_all(req.as_bytes()).await.unwrap();
            let mut head = [0u8; 64];
            let n = stream.read(&mut head).await.unwrap();
            let head_str = String::from_utf8_lossy(&head[..n]);
            assert!(
                head_str.starts_with("HTTP/1.1 200 Connection Established"),
                "expected 200 tunnel, got: {head_str}"
            );
            stream.write_all(b"opaque-tls-bytes").await.unwrap();
            let mut echoed = [0u8; 32];
            let m = stream.read(&mut echoed).await.unwrap();
            assert_eq!(&echoed[..m], b"opaque-tls-bytes");
        }

        // 4. Non-allowlisted domain is rejected with 403.
        let denied_domain = send_proxy_request(
            proxy.port(),
            format!(
                "CONNECT blocked.other.test:443 HTTP/1.1\r\nHost: blocked.other.test:443\r\nProxy-Authorization: {auth}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await;
        assert!(denied_domain.starts_with("HTTP/1.1 403"), "got: {denied_domain}");

        // 5. Anti-SSRF blocks all private/loopback/metadata/numeric IP targets with 403.
        for ssrf_target in [
            "127.0.0.1:80",
            "localhost:80",
            "10.0.0.1:443",
            "169.254.169.254:80",
            "[::1]:443",
            "[::ffff:127.0.0.1]:80",
            "0x7f000001:80",
            "127.1:80",
        ] {
            let resp = send_proxy_request(
                proxy.port(),
                format!(
                    "CONNECT {ssrf_target} HTTP/1.1\r\nHost: {ssrf_target}\r\nProxy-Authorization: {auth}\r\n\r\n"
                )
                .as_bytes(),
            )
            .await;
            assert!(
                resp.starts_with("HTTP/1.1 403"),
                "SSRF target `{ssrf_target}` must return 403, got: {resp}"
            );
        }
    }

    struct CountingApprover {
        calls: Arc<AtomicUsize>,
        outcome: DomainApprovalOutcome,
        delay: Duration,
    }

    impl DomainApprovalHandler for CountingApprover {
        fn approve(
            &self,
            _domain: String,
            _port: u16,
            _method: String,
        ) -> BoxFuture<'static, DomainApprovalOutcome> {
            let calls = self.calls.clone();
            let outcome = self.outcome;
            let delay = self.delay;
            Box::pin(async move {
                calls.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(delay).await;
                outcome
            })
        }
    }

    #[tokio::test]
    async fn unknown_domain_prompt_coalesces_concurrent_requests_and_remembers_for_session() {
        let http_upstream = start_mock_http_upstream("approved-ok").await;
        let mut map = HashMap::new();
        map.insert("registry.npmjs.test".to_string(), http_upstream);

        let calls = Arc::new(AtomicUsize::new(0));
        let approver = Arc::new(CountingApprover {
            calls: calls.clone(),
            outcome: DomainApprovalOutcome::AllowSession,
            delay: Duration::from_millis(80),
        });

        let proxy = DomainProxyHandle::start_with_test_resolver(
            &[],
            SandboxUnknownDomainPolicy::Prompt,
            Some(approver),
            Some(TestResolverOverride { map }),
        )
        .expect("start proxy");

        let auth = format!(
            "Basic {}",
            base64_encode(format!("pig:{}", proxy.token()).as_bytes())
        );
        let req = format!(
            "GET http://registry.npmjs.test/pkg HTTP/1.1\r\nHost: registry.npmjs.test\r\nProxy-Authorization: {auth}\r\n\r\n"
        );

        // Fire 5 concurrent requests for the same unknown domain.
        let mut handles = Vec::new();
        for _ in 0..5 {
            let port = proxy.port();
            let req = req.clone();
            handles.push(tokio::spawn(async move {
                send_proxy_request(port, req.as_bytes()).await
            }));
        }
        for handle in handles {
            let resp = handle.await.unwrap();
            assert!(resp.starts_with("HTTP/1.1 200 OK"), "got: {resp}");
            assert!(resp.ends_with("approved-ok"), "got: {resp}");
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "5 concurrent requests to the same unknown domain must coalesce into 1 prompt"
        );

        // Subsequent request uses the session allow cache without prompting again.
        let cached = send_proxy_request(proxy.port(), req.as_bytes()).await;
        assert!(cached.starts_with("HTTP/1.1 200 OK"), "got: {cached}");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "AllowSession must remember the domain for subsequent requests"
        );
    }
}
