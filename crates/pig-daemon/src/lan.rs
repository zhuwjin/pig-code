use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::{Arc, Mutex};

use pig_core::AgentHandle;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::rpc::RpcContext;
use crate::server::{SharedState, handle_authenticated_ws_connection, random_token};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LanConnectionStatus {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ws_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pairing_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
}

struct ActiveLanListener {
    port: u16,
    host_ip: String,
    token: String,
    shutdown: watch::Sender<bool>,
}

#[derive(Clone)]
pub struct LanManager {
    agent: Arc<AgentHandle>,
    state: Arc<Mutex<SharedState>>,
    device_name: String,
    active: Arc<Mutex<Option<ActiveLanListener>>>,
}

impl LanManager {
    pub(crate) fn new(agent: Arc<AgentHandle>, state: Arc<Mutex<SharedState>>) -> Self {
        Self {
            agent,
            state,
            device_name: default_device_name(),
            active: Arc::new(Mutex::new(None)),
        }
    }

    pub fn status(&self) -> LanConnectionStatus {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.as_ref() {
            Some(active) => build_status(&active.host_ip, active.port, &active.token, &self.device_name),
            None => LanConnectionStatus {
                enabled: false,
                address: None,
                ws_url: None,
                token: None,
                pairing_uri: None,
                device_name: Some(self.device_name.clone()),
            },
        }
    }

    pub fn enable(
        &self,
        rpc_ctx: RpcContext,
        requested_port: Option<u16>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<LanConnectionStatus, String>> + Send + '_>>
    {
        Box::pin(async move {
        // If already enabled on the same port (or default), return the current active status.
        {
            let guard = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(active) = guard.as_ref()
                && requested_port.is_none_or(|p| p == 0 || p == active.port)
            {
                return Ok(build_status(
                    &active.host_ip,
                    active.port,
                    &active.token,
                    &self.device_name,
                ));
            }
        }
        self.disable();
        let bind_port = requested_port.unwrap_or(0);
        let listener = TcpListener::bind(("0.0.0.0", bind_port))
            .await
            .map_err(|error| format!("failed to bind LAN listener on 0.0.0.0:{bind_port}: {error}"))?;
        let port = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .port();
        let host_ip = detect_lan_ipv4().to_string();
        let token = random_token();
        let (shutdown, mut shutdown_rx) = watch::channel(false);
        let status = build_status(&host_ip, port, &token, &self.device_name);

        {
            let mut guard = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = Some(ActiveLanListener {
                port,
                host_ip,
                token: token.clone(),
                shutdown,
            });
        }

        let agent = self.agent.clone();
        let state = self.state.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        let Ok((stream, _peer)) = accepted else {
                            continue;
                        };
                        let agent = agent.clone();
                        let state = state.clone();
                        let token = token.clone();
                        let rpc_ctx = rpc_ctx.clone();
                        let mut conn_shutdown = shutdown_rx.clone();
                        tokio::spawn(async move {
                            tokio::select! {
                                _ = async {
                                    while !*conn_shutdown.borrow() {
                                        if conn_shutdown.changed().await.is_err() {
                                            break;
                                        }
                                    }
                                } => {}
                                result = handle_authenticated_ws_connection(stream, agent, state, token, rpc_ctx) => {
                                    if let Err(error) = result {
                                        tracing::debug!(%error, "LAN daemon client closed");
                                    }
                                }
                            }
                        });
                    }
                }
            }
        });

        Ok(status)
        })
    }

    pub fn disable(&self) -> LanConnectionStatus {
        let previous = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(active) = previous {
            let _ = active.shutdown.send(true);
        }
        self.status()
    }

    pub async fn rotate_token(&self, rpc_ctx: RpcContext) -> Result<LanConnectionStatus, String> {
        let existing_port = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|active| active.port);
        let Some(port) = existing_port else {
            return Err("LAN access is not enabled".to_string());
        };
        self.disable();
        // Re-enable on the same port when possible, falling back to an ephemeral port if still releasing.
        match self.enable(rpc_ctx.clone(), Some(port)).await {
            Ok(status) => Ok(status),
            Err(_) => self.enable(rpc_ctx, None).await,
        }
    }
}

fn build_status(host_ip: &str, port: u16, token: &str, device_name: &str) -> LanConnectionStatus {
    let address = format!("{host_ip}:{port}");
    let ws_url = format!("ws://{address}/");
    let pairing_uri = format!(
        "pigcode://connect?mode=lan&url={}&token={}&name={}",
        percent_encode(&ws_url),
        percent_encode(token),
        percent_encode(device_name),
    );
    LanConnectionStatus {
        enabled: true,
        address: Some(address),
        ws_url: Some(ws_url),
        token: Some(token.to_string()),
        pairing_uri: Some(pairing_uri),
        device_name: Some(device_name.to_string()),
    }
}

fn is_tun_or_non_lan(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        // RFC 2544 benchmark range widely used by Clash/Mihomo/sing-box TUN virtual adapters.
        || (a == 198 && (b == 18 || b == 19))
}

fn lan_ip_priority(ip: Ipv4Addr) -> Option<u8> {
    if is_tun_or_non_lan(ip) {
        return None;
    }
    let [a, b, _, _] = ip.octets();
    if a == 192 && b == 168 {
        Some(0)
    } else if a == 10 {
        Some(1)
    } else if a == 172 && (16..=31).contains(&b) {
        // Lower than 192.168/10 because WSL2/Hyper-V/Docker bridges commonly occupy 172.16-31/12.
        Some(2)
    } else {
        Some(3)
    }
}

fn pick_best_lan_ipv4<I: IntoIterator<Item = Ipv4Addr>>(candidates: I) -> Option<Ipv4Addr> {
    candidates
        .into_iter()
        .filter_map(|ip| lan_ip_priority(ip).map(|rank| (rank, ip)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, ip)| ip)
}

fn detect_lan_ipv4() -> Ipv4Addr {
    let mut candidates = enumerate_interface_ipv4s();
    // Fallback to routing-table UDP probe if interface enumeration returned nothing.
    if candidates.is_empty()
        && let Ok(socket) = UdpSocket::bind("0.0.0.0:0")
        && socket.connect("8.8.8.8:80").is_ok()
        && let Ok(local) = socket.local_addr()
        && let IpAddr::V4(ip) = local.ip()
    {
        candidates.push(ip);
    }
    pick_best_lan_ipv4(candidates).unwrap_or(Ipv4Addr::LOCALHOST)
}

#[cfg(windows)]
fn enumerate_interface_ipv4s() -> Vec<Ipv4Addr> {
    use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
        GetAdaptersAddresses, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut buf_len: u32 = 16 * 1024;
    let mut buf: Vec<u8> = vec![0; buf_len as usize];

    for _ in 0..3 {
        let ret = unsafe {
            GetAdaptersAddresses(
                AF_INET.0 as u32,
                flags,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut buf_len,
            )
        };
        if ret == ERROR_SUCCESS.0 {
            let mut out = Vec::new();
            let mut adapter = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
            while !adapter.is_null() {
                let info = unsafe { &*adapter };
                if info.OperStatus == IfOperStatusUp
                    && info.IfType != IF_TYPE_SOFTWARE_LOOPBACK
                    && info.IfType != IF_TYPE_TUNNEL
                {
                    let mut unicast = info.FirstUnicastAddress;
                    while !unicast.is_null() {
                        let ua = unsafe { &*unicast };
                        let sa = ua.Address.lpSockaddr;
                        if !sa.is_null() {
                            let family = unsafe { (*sa).sa_family };
                            if family == AF_INET {
                                let sin = unsafe { &*(sa as *const SOCKADDR_IN) };
                                let raw = unsafe { sin.sin_addr.S_un.S_addr };
                                out.push(Ipv4Addr::from(raw.to_ne_bytes()));
                            }
                        }
                        unicast = ua.Next;
                    }
                }
                adapter = info.Next;
            }
            return out;
        }
        if ret == ERROR_BUFFER_OVERFLOW.0 {
            buf.resize(buf_len as usize, 0);
            continue;
        }
        break;
    }
    Vec::new()
}

#[cfg(unix)]
fn is_virtual_unix_interface(name: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "lo", "utun", "tun", "tap", "wg", "tailscale", "docker", "br-", "veth", "virbr", "vmnet",
        "awdl", "llw", "anpi", "bridge",
    ];
    PREFIXES.iter().any(|p| name.starts_with(p))
}

#[cfg(unix)]
fn enumerate_interface_ipv4s() -> Vec<Ipv4Addr> {
    use std::ffi::CStr;

    let mut addrs: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut addrs) } != 0 || addrs.is_null() {
        return Vec::new();
    }

    let mut physical = Vec::new();
    let mut fallback = Vec::new();
    let mut cur = addrs;
    while !cur.is_null() {
        let ifa = unsafe { &*cur };
        let flags = ifa.ifa_flags as i32;
        let is_up = (flags & libc::IFF_UP) != 0 && (flags & libc::IFF_RUNNING) != 0;
        let is_loopback = (flags & libc::IFF_LOOPBACK) != 0;
        if is_up && !is_loopback && !ifa.ifa_addr.is_null() {
            let family = unsafe { (*ifa.ifa_addr).sa_family as i32 };
            if family == libc::AF_INET {
                let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                let ip = Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes());
                let name = if ifa.ifa_name.is_null() {
                    ""
                } else {
                    unsafe { CStr::from_ptr(ifa.ifa_name) }
                        .to_str()
                        .unwrap_or("")
                };
                if is_virtual_unix_interface(name) {
                    fallback.push(ip);
                } else {
                    physical.push(ip);
                }
            }
        }
        cur = ifa.ifa_next;
    }
    unsafe { libc::freeifaddrs(addrs) };
    if physical.is_empty() {
        fallback
    } else {
        physical
    }
}

#[cfg(not(any(windows, unix)))]
fn enumerate_interface_ipv4s() -> Vec<Ipv4Addr> {
    Vec::new()
}

fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Pig Code PC".to_string())
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for byte in input.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            other => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{other:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encode_preserves_unreserved_and_encodes_url_delimiters() {
        assert_eq!(
            percent_encode("ws://192.168.1.10:8080/"),
            "ws%3A%2F%2F192.168.1.10%3A8080%2F"
        );
        assert_eq!(percent_encode("My PC_1"), "My%20PC_1");
    }

    #[test]
    fn build_status_emits_valid_pairing_uri() {
        let status = build_status("192.168.1.25", 45678, "tok-abc", "DevBox");
        assert!(status.enabled);
        assert_eq!(status.address.as_deref(), Some("192.168.1.25:45678"));
        assert_eq!(status.ws_url.as_deref(), Some("ws://192.168.1.25:45678/"));
        assert_eq!(
            status.pairing_uri.as_deref(),
            Some("pigcode://connect?mode=lan&url=ws%3A%2F%2F192.168.1.25%3A45678%2F&token=tok-abc&name=DevBox")
        );
    }

    #[test]
    fn lan_ip_selector_skips_tun_and_prefers_wifi_over_virtual_switches() {
        let picked = pick_best_lan_ipv4([
            Ipv4Addr::new(198, 18, 0, 1),   // Clash/Mihomo TUN
            Ipv4Addr::new(127, 0, 0, 1),    // loopback
            Ipv4Addr::new(169, 254, 10, 1), // link-local
            Ipv4Addr::new(172, 31, 224, 1), // Hyper-V / WSL virtual switch
            Ipv4Addr::new(192, 168, 88, 225),
        ]);
        assert_eq!(picked, Some(Ipv4Addr::new(192, 168, 88, 225)));
    }

    #[test]
    fn detect_lan_ipv4_never_returns_tun_address() {
        let ip = detect_lan_ipv4();
        let [a, b, _, _] = ip.octets();
        assert!(!(a == 198 && (b == 18 || b == 19)), "unexpected TUN IP {ip}");
        eprintln!("detected LAN IPv4: {ip}");
    }
}
