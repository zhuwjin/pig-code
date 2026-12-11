# Sandbox Architecture

Pig Code isolates model-initiated shell commands (`ExecCommand`) and governs outbound network access for built-in network tools (`FetchURL`, `Browser`) using a fail-closed, tiered OS sandbox.

## Enforcement Tiers & Capability Matrix

Full backends always take precedence. When a host cannot run its full backend, Pig Code **fails closed** by default instead of silently degrading; users must explicitly opt into `[sandbox] allow_degraded = true` to activate a write-confine-only `Partial` backend.

| Platform | Backend | Tier | Write Confine | Shell Read Deny | Kernel Network Block | Kernel Domain Proxy | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| macOS | `macos-seatbelt` (`sandbox-exec`) | `Full` | Yes | Yes | Yes | Yes | Loopback proxy rule `(allow network-outbound (remote ip "localhost:<port>"))` |
| Linux | `linux-bwrap` (`bwrap`) | `Full` | Yes | Yes | Yes | Yes | Uses `--unshare-net` + session-private `0600` UDS bridge via `pig-linux-sandbox` (no `slirp4netns`) |
| Windows | `windows-psec` (MXC PSEC) | `Full` | Yes | Yes | Yes | Yes | `NetworkEgressPolicy` default `Deny`, allowing only `127.0.0.1/32` TCP `<port>` |
| Linux (opt-in) | `linux-landlock` (Landlock v1–v5 + seccomp-BPF) | `Partial` | Yes | No (file tools retain read-deny) | Yes | ABI v4+ (Linux 6.7+) | Blocks `io_uring`, `AF_VSOCK`, `request_key`, `ptrace`, x32 ABI equivalents |
| Windows (opt-in) | `windows-restricted-token` (`WRITE_RESTRICTED` + Low-IL) | `Partial` | Yes | No (file tools retain read-deny) | No (fails closed on `block`) | No (env-only best-effort) | No admin privileges or extra user accounts required; standing workspace capability SID + revocable per-launch private `%TEMP%` |

## Configuration (`[sandbox]`)

```toml
[sandbox]
enabled = true
allow_degraded = false
network_mode = "allow"          # "allow" | "block" | "allowlist"
allowed_domains = [
  "github.com",                 # exact domain only
  "*.npmjs.org",                # subdomains only (does not match apex)
  "**.crates.io",               # apex + subdomains
]
unknown_domain_policy = "deny"  # "deny" | "prompt"
```

### Workspace / Project Layer Restrictions

A trusted workspace's `.pigcode/config.toml` may **tighten** sandbox network access (setting `network_mode = "block"`), but can never:
- disable `[sandbox] enabled`,
- enable `[sandbox] allow_degraded`,
- weaken `network_mode` from `block` or `allowlist` to `allow`, or
- alter `allowed_domains` or `unknown_domain_policy`.

## Network Modes

- **`allow` (default)**: Filesystem isolation stays enforced; outbound networking is unrestricted.
- **`block`**: Kernel-level network isolation for sandboxed commands, and built-in `FetchURL` / `Browser` tools reject outbound requests. `Full` (unrestricted) mode and the Windows Restricted Token degraded backend fail closed when `block` is configured.
- **`allowlist`**:
  - Starts a per-session embedded localhost HTTP / HTTPS `CONNECT` proxy (no TLS MITM, no custom CA certificates) protected by a 256-bit per-session `Proxy-Authorization: Basic` token verified in constant time.
  - Built-in `FetchURL` (including every redirect hop) and `Browser` (`navigate` / `new_tab`) share the exact same per-session `DomainPolicyGate` and session-remember cache (`ApprovedForSession`).
  - **Anti-SSRF & Anti-DNS-Rebinding**: normalizes WHATWG/POSIX numeric IPv4 encodings (`0x7f000001`, `127.1`, `0177.0.0.1`, `2130706433`), rejects IPv6 scope IDs (`%eth0`), blocks `localhost` / `*.localhost` and all non-public IPv4/IPv6/CGNAT/IMDS/`::ffff:0:0/96` ranges, and connects directly to validated `SocketAddr` results from `lookup_host`.
  - **Unknown Domains**: `deny` rejects with `403`; `prompt` coalesces concurrent requests for the same normalized domain into a single `ApprovalRequested` (`tool = "NetworkEgress"`) prompt with per-session remember.
