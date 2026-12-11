//! Linux degraded model-bash sandbox backed by kernel Landlock + seccomp-BPF.
//!
//! Used **only** when Bubblewrap (`bwrap`) is unavailable on the host AND the
//! user has explicitly opted into `[sandbox] allow_degraded = true`.
//!
//! Security properties and documented boundaries (`SandboxEnforcement::Partial`):
//! - Enforces kernel-level write confinement (`ReadOnly`: only `/dev/null`;
//!   `WorkspaceWrite`: authorized workspace/temp roots + `/dev/null`).
//! - Does NOT provide kernel-level arbitrary glob `deny_read` for shell
//!   subprocesses (built-in file tools keep full read-deny protection).
//! - Enforces network blocking (`NetworkPolicy::Block`) via seccomp-BPF on
//!   Linux 5.13+, blocking `io_uring`, `AF_VSOCK`, `request_key`, `ptrace`,
//!   non-`AF_UNIX` sockets, and `x86_64` x32 ABI equivalents (while keeping
//!   `recvfrom` allowed so `AF_UNIX` `socketpair` subprocess tools keep working).
//! - On Linux 6.7+ (Landlock ABI v4+), also supports kernel-enforced loopback
//!   TCP port restriction (`ProxyPortOnly`) for the embedded domain proxy.
//! - Fail-closed: any helper startup, Landlock, or seccomp failure prints
//!   `pig-linux-sandbox: <detail>` to stderr and exits with code 125 without
//!   executing the target command.

use std::ffi::OsString;
use std::io;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{NetworkPolicy, ResolvedPolicy, SandboxCapabilities, SandboxCommand, SandboxKind};

/// Helper executable shipped next to `pig-daemon` / `pig-exec-server`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const HELPER_BIN: &str = "pig-linux-sandbox";
/// Exit code emitted by `pig-linux-sandbox` when confinement fails before `exec`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const LAUNCHER_FAILURE_EXIT: i32 = 125;
/// Prefix written to stderr for every launcher-level failure.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const LAUNCHER_ERROR_PREFIX: &str = "pig-linux-sandbox: ";

const TRANSPORT_VERSION: u32 = 1;
const TRANSPORT_ENV_KEY: &str = "PIG_LINUX_SANDBOX_REQUEST";
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const BWRAP_PROXY_URL_ENV: &str = "PIG_SANDBOX_PROXY_URL";
const MAX_REQUEST_BYTES: usize = 256 * 1024;

// Landlock FS access flags (`<linux/landlock.h>`, ABI v1..v5).
const LANDLOCK_ACCESS_FS_EXECUTE: u64 = 1 << 0;
const LANDLOCK_ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
const LANDLOCK_ACCESS_FS_READ_FILE: u64 = 1 << 2;
const LANDLOCK_ACCESS_FS_READ_DIR: u64 = 1 << 3;
const LANDLOCK_ACCESS_FS_REMOVE_DIR: u64 = 1 << 4;
const LANDLOCK_ACCESS_FS_REMOVE_FILE: u64 = 1 << 5;
const LANDLOCK_ACCESS_FS_MAKE_CHAR: u64 = 1 << 6;
const LANDLOCK_ACCESS_FS_MAKE_DIR: u64 = 1 << 7;
const LANDLOCK_ACCESS_FS_MAKE_REG: u64 = 1 << 8;
const LANDLOCK_ACCESS_FS_MAKE_SOCK: u64 = 1 << 9;
const LANDLOCK_ACCESS_FS_MAKE_FIFO: u64 = 1 << 10;
const LANDLOCK_ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
const LANDLOCK_ACCESS_FS_MAKE_SYM: u64 = 1 << 12;
const LANDLOCK_ACCESS_FS_REFER: u64 = 1 << 13; // ABI v2 (Linux 5.19+)
const LANDLOCK_ACCESS_FS_TRUNCATE: u64 = 1 << 14; // ABI v3 (Linux 6.2+)
const LANDLOCK_ACCESS_FS_IOCTL_DEV: u64 = 1 << 15; // ABI v5 (Linux 6.10+)

// Landlock network access flags (`<linux/landlock.h>`, ABI v4+, Linux 6.7+).
#[allow(dead_code)]
const LANDLOCK_ACCESS_NET_BIND_TCP: u64 = 1 << 0;
#[cfg(any(target_os = "linux", test))]
const LANDLOCK_ACCESS_NET_CONNECT_TCP: u64 = 1 << 1;

const LANDLOCK_ABI_V1_FS: u64 = LANDLOCK_ACCESS_FS_EXECUTE
    | LANDLOCK_ACCESS_FS_WRITE_FILE
    | LANDLOCK_ACCESS_FS_READ_FILE
    | LANDLOCK_ACCESS_FS_READ_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_FILE
    | LANDLOCK_ACCESS_FS_MAKE_CHAR
    | LANDLOCK_ACCESS_FS_MAKE_DIR
    | LANDLOCK_ACCESS_FS_MAKE_REG
    | LANDLOCK_ACCESS_FS_MAKE_SOCK
    | LANDLOCK_ACCESS_FS_MAKE_FIFO
    | LANDLOCK_ACCESS_FS_MAKE_BLOCK
    | LANDLOCK_ACCESS_FS_MAKE_SYM;

/// Network enforcement mode passed from parent to `pig-linux-sandbox`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum LinuxLandlockNetworkMode {
    /// Allow ordinary network sockets, but still block `AF_VSOCK` and `io_uring`.
    Allow,
    /// Block all non-`AF_UNIX` networking via seccomp-BPF.
    Block,
    /// Restrict TCP `connect()` to `proxy_port` via Landlock ABI v4+ and block
    /// non-TCP / raw / UDP / `AF_VSOCK` / `io_uring` via seccomp-BPF.
    ProxyPortOnly,
}

/// Bounded JSON launch payload carried in `PIG_LINUX_SANDBOX_REQUEST`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LinuxLandlockRequest {
    pub version: u32,
    pub program: String,
    pub args: Vec<String>,
    pub workdir: String,
    pub kind: SandboxKind,
    pub writable_roots: Vec<String>,
    pub network_mode: LinuxLandlockNetworkMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_port: Option<u16>,
}

/// Bitmasks derived for a specific kernel Landlock ABI version (v1..v5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LandlockAccessMasks {
    pub abi: u32,
    pub handled_fs: u64,
    pub read_only_fs: u64,
    pub file_only_rw_fs: u64,
    pub handled_net: u64,
}

/// Derive exact filesystem and network access bitmasks for the negotiated kernel ABI.
///
/// Crucially, `file_only_rw_fs` strips directory-only bits (`READ_DIR`, `REMOVE_*`,
/// `MAKE_*`, `REFER`) because the Linux kernel rejects `landlock_add_rule` with
/// `EINVAL` if directory bits are applied to a file/device like `/dev/null`.
pub(crate) fn access_masks_for_abi(
    abi: u32,
    network_mode: LinuxLandlockNetworkMode,
) -> Option<LandlockAccessMasks> {
    if abi == 0 {
        return None;
    }
    let mut handled_fs = LANDLOCK_ABI_V1_FS;
    if abi >= 2 {
        handled_fs |= LANDLOCK_ACCESS_FS_REFER;
    }
    if abi >= 3 {
        handled_fs |= LANDLOCK_ACCESS_FS_TRUNCATE;
    }
    if abi >= 5 {
        handled_fs |= LANDLOCK_ACCESS_FS_IOCTL_DEV;
    }
    let read_only_fs =
        LANDLOCK_ACCESS_FS_EXECUTE | LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_READ_DIR;
    let mut file_only_rw_fs =
        LANDLOCK_ACCESS_FS_EXECUTE | LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_WRITE_FILE;
    if abi >= 3 {
        file_only_rw_fs |= LANDLOCK_ACCESS_FS_TRUNCATE;
    }
    if abi >= 5 {
        file_only_rw_fs |= LANDLOCK_ACCESS_FS_IOCTL_DEV;
    }
    let handled_net = if abi >= 4 && network_mode == LinuxLandlockNetworkMode::ProxyPortOnly {
        LANDLOCK_ACCESS_NET_CONNECT_TCP
    } else {
        0
    };
    Some(LandlockAccessMasks {
        abi,
        handled_fs,
        read_only_fs,
        file_only_rw_fs,
        handled_net,
    })
}

/// Encode and validate a launch request for environment transport.
pub(crate) fn encode_request(request: &LinuxLandlockRequest) -> io::Result<(OsString, OsString)> {
    validate_request(request)?;
    let encoded = serde_json::to_string(request)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    if encoded.len() > MAX_REQUEST_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Linux Landlock sandbox request exceeds {} byte limit",
                MAX_REQUEST_BYTES
            ),
        ));
    }
    if encoded.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Linux Landlock sandbox request contains NUL byte",
        ));
    }
    Ok((OsString::from(TRANSPORT_ENV_KEY), OsString::from(encoded)))
}

/// Decode and validate a launch request from environment transport.
pub(crate) fn decode_request(raw: &str) -> Result<LinuxLandlockRequest, String> {
    if raw.is_empty() {
        return Err("missing sandbox request payload".to_string());
    }
    if raw.len() > MAX_REQUEST_BYTES {
        return Err(format!(
            "sandbox request exceeds {} byte limit",
            MAX_REQUEST_BYTES
        ));
    }
    if raw.contains('\0') {
        return Err("sandbox request contains NUL byte".to_string());
    }
    let request: LinuxLandlockRequest = serde_json::from_str(raw)
        .map_err(|error| format!("invalid sandbox request JSON: {error}"))?;
    validate_request(&request).map_err(|error| error.to_string())?;
    Ok(request)
}

fn validate_request(request: &LinuxLandlockRequest) -> io::Result<()> {
    if request.version != TRANSPORT_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "unsupported Linux Landlock transport version {} (expected {})",
                request.version, TRANSPORT_VERSION
            ),
        ));
    }
    if request.program.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "sandbox command program cannot be empty",
        ));
    }
    if request.kind == SandboxKind::Unrestricted {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unrestricted commands must not enter pig-linux-sandbox",
        ));
    }
    if request.network_mode == LinuxLandlockNetworkMode::ProxyPortOnly
        && request.proxy_port.is_none_or(|port| port == 0)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "proxy-port-only mode requires a non-zero proxy port",
        ));
    }
    Ok(())
}

fn os_to_utf8(value: &OsString, label: &str) -> io::Result<String> {
    value.clone().into_string().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Linux Landlock sandbox {label} must be valid UTF-8"),
        )
    })
}

fn path_to_utf8(path: &Path, label: &str) -> io::Result<String> {
    path.to_str().map(str::to_string).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Linux Landlock sandbox {label} must be valid UTF-8"),
        )
    })
}

/// Build the launch request from a resolved sandbox policy.
pub(crate) fn build_request(
    command: &SandboxCommand,
    policy: &ResolvedPolicy,
    cwd: &Path,
    workdir: &Path,
) -> io::Result<LinuxLandlockRequest> {
    let program = os_to_utf8(&command.program, "program")?;
    let mut args = Vec::with_capacity(command.args.len());
    for arg in &command.args {
        args.push(os_to_utf8(arg, "argument")?);
    }
    let effective_workdir = if workdir.is_dir() { workdir } else { cwd };
    let workdir_str = path_to_utf8(effective_workdir, "workdir")?;
    let writable_roots = {
        let mut roots = Vec::with_capacity(policy.write.len());
        for root in &policy.write {
            if root.exists() {
                roots.push(path_to_utf8(root, "writable root")?);
            }
        }
        roots
    };
    let (network_mode, proxy_port) = match &policy.network {
        NetworkPolicy::Allow => (LinuxLandlockNetworkMode::Allow, None),
        NetworkPolicy::Block => (LinuxLandlockNetworkMode::Block, None),
        NetworkPolicy::Proxy { port, .. } => {
            #[cfg(target_os = "linux")]
            let supports_net_tcp = probe_kernel_abi().unwrap_or(0) >= 4;
            #[cfg(not(target_os = "linux"))]
            let supports_net_tcp = true;
            if supports_net_tcp {
                (LinuxLandlockNetworkMode::ProxyPortOnly, Some(*port))
            } else {
                (LinuxLandlockNetworkMode::Allow, None)
            }
        }
    };
    Ok(LinuxLandlockRequest {
        version: TRANSPORT_VERSION,
        program,
        args,
        workdir: workdir_str,
        kind: policy.kind,
        writable_roots,
        network_mode,
        proxy_port,
    })
}

#[cfg(target_os = "linux")]
fn helper_candidates(exe: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(directory) = exe.parent() {
        candidates.push(directory.join(HELPER_BIN));
        if let Some(parent) = directory.parent() {
            candidates.push(parent.join(HELPER_BIN));
        }
        let components: Vec<_> = exe.components().collect();
        let cargo_output = components.iter().any(|part| part.as_os_str() == "target")
            && components
                .iter()
                .any(|part| matches!(part.as_os_str().to_str(), Some("debug" | "release")));
        if cargo_output {
            for ancestor in directory.ancestors().skip(1).take(5) {
                let candidate = ancestor.join(HELPER_BIN);
                if !candidates.contains(&candidate) {
                    candidates.push(candidate);
                }
            }
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(HELPER_BIN);
            if !candidates.contains(&candidate) {
                candidates.push(candidate);
            }
        }
    }
    candidates
}

#[cfg(target_os = "linux")]
pub(crate) fn helper_path() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    for candidate in helper_candidates(&exe) {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "the Linux sandbox helper {HELPER_BIN} was not found next to {} or on PATH; \
             build it with `cargo build -p pig-core --bin {HELPER_BIN}`",
            exe.display()
        ),
    ))
}

/// Wrap `command` with the `pig-linux-sandbox` helper binary.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn prepare_command_with_helper(
    command: SandboxCommand,
    policy: &ResolvedPolicy,
    cwd: &Path,
    workdir: &Path,
    helper: &Path,
) -> io::Result<SandboxCommand> {
    if policy.kind == SandboxKind::Unrestricted {
        return Ok(command);
    }
    if !helper.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "the Linux sandbox helper {} does not exist",
                helper.display()
            ),
        ));
    }
    let request = build_request(&command, policy, cwd, workdir)?;
    let transport_entry = encode_request(&request)?;
    let mut env: Vec<(OsString, OsString)> = command
        .env
        .into_iter()
        .filter(|(key, _)| key != TRANSPORT_ENV_KEY)
        .collect();
    env.push(transport_entry);
    Ok(SandboxCommand {
        program: helper.as_os_str().to_os_string(),
        args: Vec::new(),
        env,
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn prepare_command(
    command: SandboxCommand,
    policy: &ResolvedPolicy,
    cwd: &Path,
    workdir: &Path,
) -> io::Result<SandboxCommand> {
    if policy.kind == SandboxKind::Unrestricted {
        return Ok(command);
    }
    let _abi = probe_kernel_abi().map_err(|detail| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("command cannot be sandboxed with Landlock: {detail}"),
        )
    })?;
    let helper = helper_path().map_err(|error| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("command cannot be sandboxed with Landlock: {error}"),
        )
    })?;
    prepare_command_with_helper(command, policy, cwd, workdir, &helper)
}

/// Capabilities reported by the Linux Landlock degraded backend for a given kernel ABI.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn capabilities_for_abi(abi: u32) -> SandboxCapabilities {
    SandboxCapabilities {
        write_confine: true,
        read_deny: false,
        // seccomp-BPF enforces full network blocking across all Linux 5.13+ kernels.
        network_block: true,
        // Landlock ABI v4+ (Linux 6.7+) enforces loopback TCP proxy port restriction in-kernel.
        domain_proxy: abi >= 4,
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn probe_status() -> super::BackendProbe {
    match (probe_kernel_abi(), helper_path()) {
        (Ok(abi), Ok(_)) => super::BackendProbe {
            backend: "linux-landlock",
            available: true,
            capabilities: capabilities_for_abi(abi),
            detail: Some(format!(
                "Linux Landlock (ABI v{abi}) + seccomp-BPF write-confine-only backend. \
                 Shell subprocesses cannot write outside authorized roots, but kernel-level \
                 read denial is unavailable."
            )),
        },
        (Err(detail), _) => super::BackendProbe {
            backend: "linux-landlock",
            available: false,
            capabilities: SandboxCapabilities::default(),
            detail: Some(detail),
        },
        (Ok(_), Err(error)) => super::BackendProbe {
            backend: "linux-landlock",
            available: false,
            capabilities: SandboxCapabilities::default(),
            detail: Some(error.to_string()),
        },
    }
}

// ---------------------------------------------------------------------------
// Classic seccomp-BPF program generator (compiled on all hosts for unit tests)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SockFilter {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

const BPF_LD: u16 = 0x00;
const BPF_W: u16 = 0x00;
const BPF_ABS: u16 = 0x20;
const BPF_ALU: u16 = 0x04;
const BPF_AND: u16 = 0x50;
const BPF_JMP: u16 = 0x05;
const BPF_JEQ: u16 = 0x10;
const BPF_K: u16 = 0x00;
const BPF_RET: u16 = 0x06;

const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO_EPERM: u32 = 0x0005_0000 | 1; // EPERM = 1
const SECCOMP_RET_ALLOW: u32 = 0x7FFF_0000;

const SECCOMP_DATA_NR_OFFSET: u32 = 0;
const SECCOMP_DATA_ARCH_OFFSET: u32 = 4;
// Little-endian low 32-bit offsets for `seccomp_data.args[0]` and `args[1]`.
const SECCOMP_DATA_ARG0_OFFSET: u32 = 16;
const SECCOMP_DATA_ARG1_OFFSET: u32 = 24;

const AF_UNIX_LINUX: u32 = 1;
const AF_INET_LINUX: u32 = 2;
const AF_INET6_LINUX: u32 = 10;
const AF_VSOCK_LINUX: u32 = 40;
const SOCK_STREAM_LINUX: u32 = 1;
const SOCK_TYPE_MASK: u32 = 0x000F;

const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
const AUDIT_ARCH_AARCH64: u32 = 0xC000_00B7;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SeccompArch {
    X86_64,
    Aarch64,
}

#[derive(Clone, Copy, Debug)]
struct ArchSyscalls {
    audit_arch: u32,
    is_x86_64: bool,
    ptrace: u32,
    process_vm_readv: u32,
    process_vm_writev: u32,
    request_key: u32,
    io_uring_setup: u32,
    io_uring_enter: u32,
    io_uring_register: u32,
    socket: u32,
    socketpair: u32,
    connect: u32,
    accept: u32,
    accept4: u32,
    bind: u32,
    listen: u32,
    getpeername: u32,
    getsockname: u32,
    shutdown: u32,
    sendto: u32,
    sendmmsg: u32,
    recvmmsg: u32,
    getsockopt: u32,
    setsockopt: u32,
}

impl SeccompArch {
    fn syscalls(self) -> ArchSyscalls {
        match self {
            Self::X86_64 => ArchSyscalls {
                audit_arch: AUDIT_ARCH_X86_64,
                is_x86_64: true,
                ptrace: 101,
                process_vm_readv: 310,
                process_vm_writev: 311,
                request_key: 249,
                io_uring_setup: 425,
                io_uring_enter: 426,
                io_uring_register: 427,
                socket: 41,
                socketpair: 53,
                connect: 42,
                accept: 43,
                accept4: 288,
                bind: 49,
                listen: 50,
                getpeername: 52,
                getsockname: 51,
                shutdown: 48,
                sendto: 44,
                sendmmsg: 307,
                recvmmsg: 299,
                getsockopt: 55,
                setsockopt: 54,
            },
            Self::Aarch64 => ArchSyscalls {
                audit_arch: AUDIT_ARCH_AARCH64,
                is_x86_64: false,
                ptrace: 117,
                process_vm_readv: 270,
                process_vm_writev: 271,
                request_key: 218,
                io_uring_setup: 425,
                io_uring_enter: 426,
                io_uring_register: 427,
                socket: 198,
                socketpair: 199,
                connect: 203,
                accept: 202,
                accept4: 242,
                bind: 200,
                listen: 201,
                getpeername: 205,
                getsockname: 204,
                shutdown: 210,
                sendto: 206,
                sendmmsg: 269,
                recvmmsg: 243,
                getsockopt: 209,
                setsockopt: 208,
            },
        }
    }
}

fn expand_x32_syscalls(syscalls: &ArchSyscalls, list: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(list.len() * 2);
    for &nr in list {
        out.push(nr);
        if syscalls.is_x86_64 {
            out.push(nr | X32_SYSCALL_BIT);
            // Separate x32 ABI syscall numbers on x86_64 (matching Codex seccomp.rs).
            let x32_nr = match nr {
                101 => Some(521), // ptrace
                299 => Some(537), // recvmmsg
                307 => Some(538), // sendmmsg
                310 => Some(539), // process_vm_readv
                311 => Some(540), // process_vm_writev
                54 => Some(541),  // setsockopt
                55 => Some(542),  // getsockopt
                _ => None,
            };
            if let Some(alt) = x32_nr {
                out.push(alt | X32_SYSCALL_BIT);
                out.push(alt);
            }
        }
    }
    out
}

fn bpf_stmt(code: u16, k: u32) -> SockFilter {
    SockFilter {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

fn bpf_jump(code: u16, k: u32, jt: u8, jf: u8) -> SockFilter {
    SockFilter { code, jt, jf, k }
}

/// Build the classic seccomp-BPF program for `arch` and `network_mode`.
///
/// Design invariants (aligned with Codex `linux-sandbox/src/seccomp.rs`):
/// - Verifies `seccomp_data.arch` and kills mismatched architectures.
/// - Always denies `io_uring_setup/enter/register` and `AF_VSOCK` sockets.
/// - On `x86_64`, mirrors every restricted syscall with `X32_SYSCALL_BIT` and
///   separate x32 numbers so x32 callers cannot bypass the filter.
/// - In `Block` mode, denies `ptrace`, `process_vm_*`, `request_key`, and
///   network syscalls while keeping `AF_UNIX` `socket`/`socketpair` and
///   `recvfrom` allowed so subprocess tooling (`cargo clippy`, etc.) works.
/// - In `ProxyPortOnly` mode, restricts `socket()` to `AF_UNIX` or
///   `AF_INET`/`AF_INET6` with `SOCK_STREAM` (blocking UDP/RAW DNS exfiltration)
///   and `socketpair()` to `AF_UNIX`.
pub(crate) fn build_seccomp_filter(
    arch: SeccompArch,
    network_mode: LinuxLandlockNetworkMode,
) -> Vec<SockFilter> {
    let sc = arch.syscalls();
    let mut denied_nrs: Vec<u32> = vec![sc.io_uring_setup, sc.io_uring_enter, sc.io_uring_register];
    if network_mode != LinuxLandlockNetworkMode::Allow {
        denied_nrs.extend_from_slice(&[
            sc.ptrace,
            sc.process_vm_readv,
            sc.process_vm_writev,
            sc.request_key,
        ]);
    }
    if network_mode == LinuxLandlockNetworkMode::Block {
        // Deliberately omit `recvfrom`: allowing it keeps `AF_UNIX` socketpair
        // subprocess helpers (e.g. `cargo clippy`) functional.
        denied_nrs.extend_from_slice(&[
            sc.connect,
            sc.accept,
            sc.accept4,
            sc.bind,
            sc.listen,
            sc.getpeername,
            sc.getsockname,
            sc.shutdown,
            sc.sendto,
            sc.sendmmsg,
            sc.recvmmsg,
            sc.getsockopt,
            sc.setsockopt,
        ]);
    }
    let denied = expand_x32_syscalls(&sc, &denied_nrs);
    let socket_nrs = expand_x32_syscalls(&sc, &[sc.socket]);
    let socketpair_nrs = expand_x32_syscalls(&sc, &[sc.socketpair]);

    // Tail blocks emitted at the end so all conditional jumps target known indices:
    //   [socket_check_block]
    //   [socketpair_check_block]
    //   [ret_allow]
    //   [ret_eperm]
    //   [ret_kill]
    let socket_check: Vec<SockFilter> = match network_mode {
        LinuxLandlockNetworkMode::Allow => {
            // Deny only AF_VSOCK; allow everything else.
            vec![
                bpf_stmt(BPF_LD | BPF_W | BPF_ABS, SECCOMP_DATA_ARG0_OFFSET),
                // if arg0 == AF_VSOCK -> EPERM, else ALLOW (patched below)
                bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, AF_VSOCK_LINUX, 0, 0),
            ]
        }
        LinuxLandlockNetworkMode::Block => {
            // Allow only AF_UNIX; deny all other domains.
            vec![
                bpf_stmt(BPF_LD | BPF_W | BPF_ABS, SECCOMP_DATA_ARG0_OFFSET),
                // if arg0 == AF_UNIX -> ALLOW, else EPERM (patched below)
                bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, AF_UNIX_LINUX, 0, 0),
            ]
        }
        LinuxLandlockNetworkMode::ProxyPortOnly => {
            // Allow AF_UNIX unconditionally; allow AF_INET/AF_INET6 only with SOCK_STREAM.
            // 0: ld arg0 (domain)
            // 1: jeq AF_UNIX -> ALLOW, else next
            // 2: jeq AF_INET -> +1 (idx 4), else next
            // 3: jeq AF_INET6 -> +0 (idx 4), else EPERM
            // 4: ld arg1 (type)
            // 5: and SOCK_TYPE_MASK
            // 6: jeq SOCK_STREAM -> ALLOW, else EPERM
            vec![
                bpf_stmt(BPF_LD | BPF_W | BPF_ABS, SECCOMP_DATA_ARG0_OFFSET),
                bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, AF_UNIX_LINUX, 0, 0),
                bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, AF_INET_LINUX, 1, 0),
                bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, AF_INET6_LINUX, 0, 0),
                bpf_stmt(BPF_LD | BPF_W | BPF_ABS, SECCOMP_DATA_ARG1_OFFSET),
                bpf_stmt(BPF_ALU | BPF_AND | BPF_K, SOCK_TYPE_MASK),
                bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, SOCK_STREAM_LINUX, 0, 0),
            ]
        }
    };

    let socketpair_check: Vec<SockFilter> = match network_mode {
        LinuxLandlockNetworkMode::Allow => {
            // Deny only AF_VSOCK; allow everything else.
            vec![
                bpf_stmt(BPF_LD | BPF_W | BPF_ABS, SECCOMP_DATA_ARG0_OFFSET),
                bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, AF_VSOCK_LINUX, 0, 0),
            ]
        }
        LinuxLandlockNetworkMode::Block | LinuxLandlockNetworkMode::ProxyPortOnly => {
            // Allow only AF_UNIX.
            vec![
                bpf_stmt(BPF_LD | BPF_W | BPF_ABS, SECCOMP_DATA_ARG0_OFFSET),
                bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, AF_UNIX_LINUX, 0, 0),
            ]
        }
    };

    // Layout:
    // 0: ld arch
    // 1: jeq expected_arch -> next (jt=0), else ret_kill
    // 2: ld nr
    // 3..(3 + denied.len()): jeq nr -> ret_eperm
    // .. + socket_nrs.len(): jeq nr -> socket_check
    // .. + socketpair_nrs.len(): jeq nr -> socketpair_check
    // [default]: ret ALLOW
    // [socket_check]
    // [socketpair_check]
    // [ret_allow]
    // [ret_eperm]
    // [ret_kill]
    let header_len = 3;
    let dispatch_len = denied.len() + socket_nrs.len() + socketpair_nrs.len();
    let default_allow_idx = header_len + dispatch_len;
    let socket_check_idx = default_allow_idx + 1;
    let socketpair_check_idx = socket_check_idx + socket_check.len();
    let ret_allow_idx = socketpair_check_idx + socketpair_check.len();
    let ret_eperm_idx = ret_allow_idx + 1;
    let ret_kill_idx = ret_eperm_idx + 1;

    let offset = |from: usize, to: usize| -> u8 {
        let delta = to
            .checked_sub(from + 1)
            .expect("BPF jump must move forward");
        u8::try_from(delta).expect("seccomp BPF jump fits in u8")
    };

    let mut prog = Vec::with_capacity(ret_kill_idx + 1);
    prog.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, SECCOMP_DATA_ARCH_OFFSET));
    prog.push(bpf_jump(
        BPF_JMP | BPF_JEQ | BPF_K,
        sc.audit_arch,
        0,
        offset(1, ret_kill_idx),
    ));
    prog.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, SECCOMP_DATA_NR_OFFSET));

    for nr in denied {
        let idx = prog.len();
        prog.push(bpf_jump(
            BPF_JMP | BPF_JEQ | BPF_K,
            nr,
            offset(idx, ret_eperm_idx),
            0,
        ));
    }
    for nr in socket_nrs {
        let idx = prog.len();
        prog.push(bpf_jump(
            BPF_JMP | BPF_JEQ | BPF_K,
            nr,
            offset(idx, socket_check_idx),
            0,
        ));
    }
    for nr in socketpair_nrs {
        let idx = prog.len();
        prog.push(bpf_jump(
            BPF_JMP | BPF_JEQ | BPF_K,
            nr,
            offset(idx, socketpair_check_idx),
            0,
        ));
    }

    assert_eq!(prog.len(), default_allow_idx);
    prog.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW));

    // Emit patched socket_check block.
    assert_eq!(prog.len(), socket_check_idx);
    match network_mode {
        LinuxLandlockNetworkMode::Allow => {
            prog.push(socket_check[0]);
            let idx = prog.len();
            prog.push(bpf_jump(
                BPF_JMP | BPF_JEQ | BPF_K,
                AF_VSOCK_LINUX,
                offset(idx, ret_eperm_idx),
                offset(idx, ret_allow_idx),
            ));
        }
        LinuxLandlockNetworkMode::Block => {
            prog.push(socket_check[0]);
            let idx = prog.len();
            prog.push(bpf_jump(
                BPF_JMP | BPF_JEQ | BPF_K,
                AF_UNIX_LINUX,
                offset(idx, ret_allow_idx),
                offset(idx, ret_eperm_idx),
            ));
        }
        LinuxLandlockNetworkMode::ProxyPortOnly => {
            prog.push(socket_check[0]);
            let idx1 = prog.len();
            prog.push(bpf_jump(
                BPF_JMP | BPF_JEQ | BPF_K,
                AF_UNIX_LINUX,
                offset(idx1, ret_allow_idx),
                0,
            ));
            prog.push(socket_check[2]);
            let idx3 = prog.len();
            prog.push(bpf_jump(
                BPF_JMP | BPF_JEQ | BPF_K,
                AF_INET6_LINUX,
                0,
                offset(idx3, ret_eperm_idx),
            ));
            prog.push(socket_check[4]);
            prog.push(socket_check[5]);
            let idx6 = prog.len();
            prog.push(bpf_jump(
                BPF_JMP | BPF_JEQ | BPF_K,
                SOCK_STREAM_LINUX,
                offset(idx6, ret_allow_idx),
                offset(idx6, ret_eperm_idx),
            ));
        }
    }

    // Emit patched socketpair_check block.
    assert_eq!(prog.len(), socketpair_check_idx);
    match network_mode {
        LinuxLandlockNetworkMode::Allow => {
            prog.push(socketpair_check[0]);
            let idx = prog.len();
            prog.push(bpf_jump(
                BPF_JMP | BPF_JEQ | BPF_K,
                AF_VSOCK_LINUX,
                offset(idx, ret_eperm_idx),
                offset(idx, ret_allow_idx),
            ));
        }
        LinuxLandlockNetworkMode::Block | LinuxLandlockNetworkMode::ProxyPortOnly => {
            prog.push(socketpair_check[0]);
            let idx = prog.len();
            prog.push(bpf_jump(
                BPF_JMP | BPF_JEQ | BPF_K,
                AF_UNIX_LINUX,
                offset(idx, ret_allow_idx),
                offset(idx, ret_eperm_idx),
            ));
        }
    }

    assert_eq!(prog.len(), ret_allow_idx);
    prog.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW));
    assert_eq!(prog.len(), ret_eperm_idx);
    prog.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ERRNO_EPERM));
    assert_eq!(prog.len(), ret_kill_idx);
    prog.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS));
    prog
}

// ---------------------------------------------------------------------------
// Linux-only kernel Landlock + seccomp execution path
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod linux_runtime {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::io::AsRawFd as _;
    use std::sync::OnceLock;

    // Universal Linux Landlock syscall numbers (`<asm-generic/unistd.h>`).
    const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
    const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
    const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;

    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1 << 0;
    const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;
    const LANDLOCK_RULE_NET_PORT: u32 = 2;

    #[repr(C)]
    struct LandlockRulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
    }

    // Kernel header `<linux/landlock.h>` marks `landlock_path_beneath_attr` as packed (12 bytes).
    #[repr(C, packed)]
    struct LandlockPathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    #[repr(C)]
    struct LandlockNetPortAttr {
        allowed_access: u64,
        port: u64,
    }

    #[repr(C)]
    struct SockFprog {
        len: u16,
        filter: *const SockFilter,
    }

    /// Probe the kernel's Landlock ABI version (read-only, cached per process).
    pub(super) fn probe_kernel_abi() -> Result<u32, String> {
        static PROBE: OnceLock<Result<u32, String>> = OnceLock::new();
        PROBE
            .get_or_init(|| {
                let rc = unsafe {
                    libc::syscall(
                        SYS_LANDLOCK_CREATE_RULESET,
                        std::ptr::null::<libc::c_void>(),
                        0usize,
                        LANDLOCK_CREATE_RULESET_VERSION,
                    )
                };
                if rc < 0 {
                    let err = io::Error::last_os_error();
                    return Err(format!(
                        "Linux kernel Landlock is unavailable ({err}); requires Linux 5.13+ \
                         with CONFIG_SECURITY_LANDLOCK enabled"
                    ));
                }
                let abi = u32::try_from(rc).unwrap_or(0);
                if abi == 0 {
                    return Err("Linux kernel reported Landlock ABI version 0".to_string());
                }
                Ok(abi)
            })
            .clone()
    }

    fn add_path_rule(ruleset_fd: i32, path: &Path, allowed_access: u64) -> Result<(), String> {
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| format!("path contains NUL byte: {}", path.display()))?;
        let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if fd < 0 {
            let err = io::Error::last_os_error();
            return Err(format!("open({}, O_PATH) failed: {err}", path.display()));
        }
        let attr = LandlockPathBeneathAttr {
            allowed_access,
            parent_fd: fd,
        };
        let rc = unsafe {
            libc::syscall(
                SYS_LANDLOCK_ADD_RULE,
                ruleset_fd,
                LANDLOCK_RULE_PATH_BENEATH,
                &attr as *const LandlockPathBeneathAttr,
                0u32,
            )
        };
        let err = if rc < 0 {
            Some(io::Error::last_os_error())
        } else {
            None
        };
        unsafe {
            libc::close(fd);
        }
        if let Some(err) = err {
            return Err(format!(
                "landlock_add_rule(PATH_BENEATH, {}) failed: {err}",
                path.display()
            ));
        }
        Ok(())
    }

    fn add_net_port_rule(ruleset_fd: i32, port: u16, allowed_access: u64) -> Result<(), String> {
        let attr = LandlockNetPortAttr {
            allowed_access,
            port: u64::from(port),
        };
        let rc = unsafe {
            libc::syscall(
                SYS_LANDLOCK_ADD_RULE,
                ruleset_fd,
                LANDLOCK_RULE_NET_PORT,
                &attr as *const LandlockNetPortAttr,
                0u32,
            )
        };
        if rc < 0 {
            let err = io::Error::last_os_error();
            return Err(format!(
                "landlock_add_rule(NET_PORT, {port}) failed: {err}"
            ));
        }
        Ok(())
    }

    fn apply_landlock(request: &LinuxLandlockRequest) -> Result<(), String> {
        let abi = probe_kernel_abi()?;
        let masks = access_masks_for_abi(abi, request.network_mode)
            .ok_or_else(|| "Landlock ABI version 0 is unusable".to_string())?;
        if request.network_mode == LinuxLandlockNetworkMode::ProxyPortOnly && abi < 4 {
            return Err(format!(
                "proxy-port-only mode requires Landlock ABI v4+ (Linux 6.7+); kernel supports v{abi}"
            ));
        }

        let attr = LandlockRulesetAttr {
            handled_access_fs: masks.handled_fs,
            handled_access_net: masks.handled_net,
        };
        let attr_size = if abi >= 4 && masks.handled_net != 0 {
            std::mem::size_of::<LandlockRulesetAttr>()
        } else {
            std::mem::size_of::<u64>()
        };
        let ruleset_fd = unsafe {
            libc::syscall(
                SYS_LANDLOCK_CREATE_RULESET,
                &attr as *const LandlockRulesetAttr,
                attr_size,
                0u32,
            )
        };
        if ruleset_fd < 0 {
            let err = io::Error::last_os_error();
            return Err(format!("landlock_create_ruleset failed: {err}"));
        }
        let ruleset_fd = ruleset_fd as i32;

        let setup_result = (|| -> Result<(), String> {
            // 1. Read + execute across `/`.
            add_path_rule(ruleset_fd, Path::new("/"), masks.read_only_fs)?;
            // 2. Allow writing to `/dev/null` with file-compatible bits only.
            let dev_null = Path::new("/dev/null");
            if dev_null.exists() {
                add_path_rule(ruleset_fd, dev_null, masks.file_only_rw_fs)?;
            }
            // 3. Grant write access only to explicitly authorized roots.
            for root in &request.writable_roots {
                let path = Path::new(root);
                let meta = match std::fs::metadata(path) {
                    Ok(meta) => meta,
                    Err(_) => continue,
                };
                let access = if meta.is_dir() {
                    masks.handled_fs
                } else {
                    masks.file_only_rw_fs
                };
                add_path_rule(ruleset_fd, path, access)?;
            }
            // 4. Optional Landlock ABI v4+ TCP connect port allowlist for proxy mode.
            if masks.handled_net != 0
                && let Some(port) = request.proxy_port
            {
                add_net_port_rule(ruleset_fd, port, LANDLOCK_ACCESS_NET_CONNECT_TCP)?;
            }
            let restrict_rc =
                unsafe { libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset_fd, 0u32) };
            if restrict_rc < 0 {
                let err = io::Error::last_os_error();
                return Err(format!("landlock_restrict_self failed: {err}"));
            }
            Ok(())
        })();

        unsafe {
            libc::close(ruleset_fd);
        }
        setup_result
    }

    fn current_seccomp_arch() -> Result<SeccompArch, String> {
        #[cfg(target_arch = "x86_64")]
        {
            Ok(SeccompArch::X86_64)
        }
        #[cfg(target_arch = "aarch64")]
        {
            Ok(SeccompArch::Aarch64)
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            Err("unsupported Linux CPU architecture for seccomp-BPF".to_string())
        }
    }

    fn apply_seccomp(network_mode: LinuxLandlockNetworkMode) -> Result<(), String> {
        let arch = current_seccomp_arch()?;
        let filter = build_seccomp_filter(arch, network_mode);
        let len = u16::try_from(filter.len())
            .map_err(|_| "seccomp BPF filter exceeds u16 length".to_string())?;
        let prog = SockFprog {
            len,
            filter: filter.as_ptr(),
        };
        let rc = unsafe {
            libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER,
                &prog as *const SockFprog,
            )
        };
        if rc != 0 {
            let err = io::Error::last_os_error();
            return Err(format!("prctl(PR_SET_SECCOMP) failed: {err}"));
        }
        Ok(())
    }

    fn set_pdeathsig_and_no_new_privs() -> Result<(), String> {
        // Best-effort death signal so an orphaned helper does not outlive its parent.
        let _ = unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) };
        let rc = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            return Err(format!("prctl(PR_SET_NO_NEW_PRIVS) failed: {err}"));
        }
        Ok(())
    }

    fn exec_command(request: &LinuxLandlockRequest) -> Result<(), String> {
        if !request.workdir.is_empty() {
            let dir = Path::new(&request.workdir);
            if dir.is_dir() {
                std::env::set_current_dir(dir).map_err(|error| {
                    format!("chdir({}) failed: {error}", request.workdir)
                })?;
            }
        }
        // Keep stdin/stdout/stderr intact; `execvp` replaces this process image.
        let _ = io::stdout().as_raw_fd();
        let program = CString::new(request.program.as_str())
            .map_err(|_| "program name contains NUL byte".to_string())?;
        let mut argv_cstrings = Vec::with_capacity(request.args.len() + 1);
        argv_cstrings.push(program.clone());
        for arg in &request.args {
            argv_cstrings.push(
                CString::new(arg.as_str())
                    .map_err(|_| "argument contains NUL byte".to_string())?,
            );
        }
        let mut argv_ptrs: Vec<*const libc::c_char> =
            argv_cstrings.iter().map(|s| s.as_ptr()).collect();
        argv_ptrs.push(std::ptr::null());
        unsafe {
            libc::execvp(program.as_ptr(), argv_ptrs.as_ptr());
        }
        let err = io::Error::last_os_error();
        Err(format!("execvp({}) failed: {err}", request.program))
    }

    fn rewrite_proxy_url_port(host_url: &str, inner_port: u16) -> Result<String, String> {
        let Some(rest) = host_url.strip_prefix("http://") else {
            return Err("invalid proxy URL scheme".to_string());
        };
        let Some((userinfo, _host_port)) = rest.split_once('@') else {
            return Err("proxy URL missing credentials".to_string());
        };
        Ok(format!("http://{userinfo}@127.0.0.1:{inner_port}"))
    }

    fn run_bwrap_proxy_bridge(args: &[String]) -> Result<i32, String> {
        // Expected: ["--bwrap-proxy-bridge", <uds_path>, "--", <program>, <args...>]
        let uds_path = args
            .get(1)
            .ok_or_else(|| "missing Unix socket path after --bwrap-proxy-bridge".to_string())?;
        if args.get(2).map(String::as_str) != Some("--") {
            return Err("expected `--` after --bwrap-proxy-bridge <uds_path>".to_string());
        }
        let program = args
            .get(3)
            .ok_or_else(|| "missing target program after `--`".to_string())?;
        let child_args = &args[4..];

        let host_proxy_url = std::env::var(BWRAP_PROXY_URL_ENV)
            .map_err(|_| format!("missing {BWRAP_PROXY_URL_ENV} environment variable"))?;
        unsafe {
            std::env::remove_var(BWRAP_PROXY_URL_ENV);
        }

        let listener = std::net::TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("bind inner loopback proxy listener failed: {e}"))?;
        let inner_port = listener
            .local_addr()
            .map_err(|e| format!("query inner listener address failed: {e}"))?
            .port();
        let inner_proxy_url = rewrite_proxy_url_port(&host_proxy_url, inner_port)?;

        let uds_target = PathBuf::from(uds_path);
        let active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = stop.clone();
        std::thread::spawn(move || {
            use std::os::unix::net::UnixStream;
            use std::sync::atomic::Ordering;
            const MAX_BRIDGE_CONNS: usize = 64;

            for incoming in listener.incoming() {
                if stop_bg.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(tcp) = incoming else {
                    continue;
                };
                if active.load(Ordering::Relaxed) >= MAX_BRIDGE_CONNS {
                    drop(tcp);
                    continue;
                }
                let active_conn = active.clone();
                let target = uds_target.clone();
                active_conn.fetch_add(1, Ordering::Relaxed);
                std::thread::spawn(move || {
                    if let Ok(uds) = UnixStream::connect(&target) {
                        if let (Ok(mut tcp_r), Ok(mut uds_w)) = (tcp.try_clone(), uds.try_clone()) {
                            let mut tcp_w = tcp;
                            let mut uds_r = uds;
                            let t = std::thread::spawn(move || {
                                let _ = io::copy(&mut tcp_r, &mut uds_w);
                                let _ = uds_w.shutdown(std::net::Shutdown::Write);
                            });
                            let _ = io::copy(&mut uds_r, &mut tcp_w);
                            let _ = tcp_w.shutdown(std::net::Shutdown::Write);
                            let _ = t.join();
                        }
                    }
                    active_conn.fetch_sub(1, Ordering::Relaxed);
                });
            }
        });

        let mut cmd = std::process::Command::new(program);
        cmd.args(child_args);
        for (key, val) in super::super::proxy::proxy_env_vars_for_url(&inner_proxy_url) {
            cmd.env(key, val);
        }
        let status = cmd
            .status()
            .map_err(|e| format!("spawn {program} inside bwrap proxy bridge failed: {e}"))?;
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        Ok(status.code().unwrap_or(1))
    }

    pub(super) fn run_helper() -> i32 {
        let cli_args: Vec<String> = std::env::args().skip(1).collect();
        if cli_args.first().map(String::as_str) == Some("--bwrap-proxy-bridge") {
            return match run_bwrap_proxy_bridge(&cli_args) {
                Ok(code) => code,
                Err(detail) => {
                    eprintln!("{LAUNCHER_ERROR_PREFIX}{detail}");
                    LAUNCHER_FAILURE_EXIT
                }
            };
        }
        let raw = std::env::var(TRANSPORT_ENV_KEY).unwrap_or_default();
        // Scrub transport env before applying confinement or execing the command.
        unsafe {
            std::env::remove_var(TRANSPORT_ENV_KEY);
        }
        let result = (|| -> Result<(), String> {
            let request = decode_request(&raw)?;
            set_pdeathsig_and_no_new_privs()?;
            apply_landlock(&request)?;
            apply_seccomp(request.network_mode)?;
            exec_command(&request)
        })();
        match result {
            Ok(()) => 0,
            Err(detail) => {
                eprintln!("{LAUNCHER_ERROR_PREFIX}{detail}");
                LAUNCHER_FAILURE_EXIT
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn probe_kernel_abi() -> Result<u32, String> {
    linux_runtime::probe_kernel_abi()
}

/// Entry point for the `pig-linux-sandbox` helper binary.
#[cfg(target_os = "linux")]
pub(crate) fn helper_main() -> i32 {
    linux_runtime::run_helper()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lightweight classic BPF interpreter to verify seccomp filter behavior
    /// across x86_64 (including x32) and aarch64 on every host OS.
    fn eval_bpf(prog: &[SockFilter], arch: u32, nr: u32, arg0: u32, arg1: u32) -> u32 {
        let mut pc: usize = 0;
        let mut acc: u32 = 0;
        for _ in 0..512 {
            let ins = prog[pc];
            match ins.code {
                c if c == (BPF_LD | BPF_W | BPF_ABS) => {
                    acc = match ins.k {
                        SECCOMP_DATA_NR_OFFSET => nr,
                        SECCOMP_DATA_ARCH_OFFSET => arch,
                        SECCOMP_DATA_ARG0_OFFSET => arg0,
                        SECCOMP_DATA_ARG1_OFFSET => arg1,
                        other => panic!("unexpected BPF load offset {other}"),
                    };
                    pc += 1;
                }
                c if c == (BPF_ALU | BPF_AND | BPF_K) => {
                    acc &= ins.k;
                    pc += 1;
                }
                c if c == (BPF_JMP | BPF_JEQ | BPF_K) => {
                    pc += 1 + usize::from(if acc == ins.k { ins.jt } else { ins.jf });
                }
                c if c == (BPF_RET | BPF_K) => return ins.k,
                other => panic!("unexpected BPF opcode {other:#x}"),
            }
        }
        panic!("BPF program did not terminate");
    }

    #[test]
    fn access_masks_strip_directory_bits_for_files_across_abi_versions() {
        assert!(access_masks_for_abi(0, LinuxLandlockNetworkMode::Allow).is_none());

        let v1 = access_masks_for_abi(1, LinuxLandlockNetworkMode::Block).expect("v1");
        assert_eq!(v1.handled_fs & LANDLOCK_ACCESS_FS_TRUNCATE, 0);
        assert_eq!(v1.file_only_rw_fs & LANDLOCK_ACCESS_FS_MAKE_DIR, 0);
        assert_eq!(v1.file_only_rw_fs & LANDLOCK_ACCESS_FS_READ_DIR, 0);
        assert_ne!(v1.file_only_rw_fs & LANDLOCK_ACCESS_FS_WRITE_FILE, 0);
        assert_eq!(v1.handled_net, 0);

        let v3 = access_masks_for_abi(3, LinuxLandlockNetworkMode::ProxyPortOnly).expect("v3");
        assert_ne!(v3.handled_fs & LANDLOCK_ACCESS_FS_REFER, 0);
        assert_ne!(v3.handled_fs & LANDLOCK_ACCESS_FS_TRUNCATE, 0);
        assert_ne!(v3.file_only_rw_fs & LANDLOCK_ACCESS_FS_TRUNCATE, 0);
        assert_eq!(v3.handled_net, 0, "ABI v3 has no TCP port rules");

        let v4 = access_masks_for_abi(4, LinuxLandlockNetworkMode::ProxyPortOnly).expect("v4");
        assert_eq!(v4.handled_net, LANDLOCK_ACCESS_NET_CONNECT_TCP);

        let v5 = access_masks_for_abi(5, LinuxLandlockNetworkMode::Allow).expect("v5");
        assert_ne!(v5.handled_fs & LANDLOCK_ACCESS_FS_IOCTL_DEV, 0);
        assert_ne!(v5.file_only_rw_fs & LANDLOCK_ACCESS_FS_IOCTL_DEV, 0);
        assert_eq!(v5.handled_net, 0);
    }

    #[test]
    fn transport_round_trips_and_rejects_invalid_requests() {
        let req = LinuxLandlockRequest {
            version: TRANSPORT_VERSION,
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "echo hi".into()],
            workdir: "/tmp/work".into(),
            kind: SandboxKind::Restricted,
            writable_roots: vec!["/tmp/work".into()],
            network_mode: LinuxLandlockNetworkMode::Block,
            proxy_port: None,
        };
        let (key, val) = encode_request(&req).expect("encode");
        assert_eq!(key, OsString::from(TRANSPORT_ENV_KEY));
        let decoded = decode_request(val.to_str().unwrap()).expect("decode");
        assert_eq!(decoded, req);

        let mut bad_ver = req.clone();
        bad_ver.version = 99;
        assert!(encode_request(&bad_ver).is_err());

        let mut unrestricted = req.clone();
        unrestricted.kind = SandboxKind::Unrestricted;
        assert!(encode_request(&unrestricted).is_err());

        let mut missing_port = req;
        missing_port.network_mode = LinuxLandlockNetworkMode::ProxyPortOnly;
        missing_port.proxy_port = None;
        assert!(encode_request(&missing_port).is_err());
    }

    #[test]
    fn seccomp_block_mode_enforces_x86_64_x32_vsock_io_uring_and_keeps_recvfrom() {
        let prog = build_seccomp_filter(SeccompArch::X86_64, LinuxLandlockNetworkMode::Block);
        let sc = SeccompArch::X86_64.syscalls();

        // Wrong architecture is killed fail-closed.
        assert_eq!(
            eval_bpf(&prog, AUDIT_ARCH_AARCH64, sc.socket, AF_UNIX_LINUX, 0),
            SECCOMP_RET_KILL_PROCESS
        );
        // AF_UNIX socket and socketpair remain allowed.
        assert_eq!(
            eval_bpf(&prog, AUDIT_ARCH_X86_64, sc.socket, AF_UNIX_LINUX, 0),
            SECCOMP_RET_ALLOW
        );
        assert_eq!(
            eval_bpf(&prog, AUDIT_ARCH_X86_64, sc.socketpair, AF_UNIX_LINUX, 0),
            SECCOMP_RET_ALLOW
        );
        // AF_INET, AF_INET6, AF_VSOCK sockets are denied with EPERM (native + x32).
        for domain in [AF_INET_LINUX, AF_INET6_LINUX, AF_VSOCK_LINUX] {
            assert_eq!(
                eval_bpf(&prog, AUDIT_ARCH_X86_64, sc.socket, domain, 0),
                SECCOMP_RET_ERRNO_EPERM
            );
            assert_eq!(
                eval_bpf(
                    &prog,
                    AUDIT_ARCH_X86_64,
                    sc.socket | X32_SYSCALL_BIT,
                    domain,
                    0
                ),
                SECCOMP_RET_ERRNO_EPERM
            );
        }
        // io_uring, ptrace (including x32 #521), request_key, connect are denied.
        for nr in [
            sc.io_uring_setup,
            sc.io_uring_enter,
            sc.ptrace,
            521 | X32_SYSCALL_BIT,
            sc.request_key,
            sc.connect,
            sc.connect | X32_SYSCALL_BIT,
        ] {
            assert_eq!(
                eval_bpf(&prog, AUDIT_ARCH_X86_64, nr, 0, 0),
                SECCOMP_RET_ERRNO_EPERM,
                "syscall {nr} must be denied"
            );
        }
        // `recvfrom` (x86_64 nr 45) must stay allowed for cargo clippy / socketpair tools.
        assert_eq!(
            eval_bpf(&prog, AUDIT_ARCH_X86_64, 45, 0, 0),
            SECCOMP_RET_ALLOW
        );
    }

    #[test]
    fn seccomp_allow_mode_still_blocks_vsock_and_io_uring_on_aarch64() {
        let prog = build_seccomp_filter(SeccompArch::Aarch64, LinuxLandlockNetworkMode::Allow);
        let sc = SeccompArch::Aarch64.syscalls();

        assert_eq!(
            eval_bpf(&prog, AUDIT_ARCH_AARCH64, sc.socket, AF_INET_LINUX, 0),
            SECCOMP_RET_ALLOW
        );
        assert_eq!(
            eval_bpf(&prog, AUDIT_ARCH_AARCH64, sc.socket, AF_VSOCK_LINUX, 0),
            SECCOMP_RET_ERRNO_EPERM
        );
        assert_eq!(
            eval_bpf(&prog, AUDIT_ARCH_AARCH64, sc.io_uring_setup, 0, 0),
            SECCOMP_RET_ERRNO_EPERM
        );
    }

    #[test]
    fn seccomp_proxy_port_mode_allows_tcp_stream_and_blocks_udp_and_raw() {
        let prog =
            build_seccomp_filter(SeccompArch::X86_64, LinuxLandlockNetworkMode::ProxyPortOnly);
        let sc = SeccompArch::X86_64.syscalls();

        // SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC is allowed on AF_INET/AF_INET6.
        let tcp_flags = SOCK_STREAM_LINUX | 0x800 | 0x80000;
        assert_eq!(
            eval_bpf(&prog, AUDIT_ARCH_X86_64, sc.socket, AF_INET_LINUX, tcp_flags),
            SECCOMP_RET_ALLOW
        );
        assert_eq!(
            eval_bpf(
                &prog,
                AUDIT_ARCH_X86_64,
                sc.socket,
                AF_INET6_LINUX,
                tcp_flags
            ),
            SECCOMP_RET_ALLOW
        );
        // SOCK_DGRAM (2) and SOCK_RAW (3) on AF_INET are blocked to stop UDP/DNS bypass.
        assert_eq!(
            eval_bpf(&prog, AUDIT_ARCH_X86_64, sc.socket, AF_INET_LINUX, 2),
            SECCOMP_RET_ERRNO_EPERM
        );
        assert_eq!(
            eval_bpf(&prog, AUDIT_ARCH_X86_64, sc.socket, AF_INET_LINUX, 3),
            SECCOMP_RET_ERRNO_EPERM
        );
        // AF_UNIX stays allowed.
        assert_eq!(
            eval_bpf(&prog, AUDIT_ARCH_X86_64, sc.socket, AF_UNIX_LINUX, 2),
            SECCOMP_RET_ALLOW
        );
        // AF_VSOCK stays blocked.
        assert_eq!(
            eval_bpf(
                &prog,
                AUDIT_ARCH_X86_64,
                sc.socket,
                AF_VSOCK_LINUX,
                SOCK_STREAM_LINUX
            ),
            SECCOMP_RET_ERRNO_EPERM
        );
    }

    #[test]
    fn prepare_command_with_helper_wraps_command_and_replaces_stale_transport_env() {
        let dir = std::env::temp_dir().join(format!(
            "pig-landlock-unit-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake_helper = dir.join("fake-helper");
        std::fs::write(&fake_helper, "stub").unwrap();

        let policy = ResolvedPolicy {
            kind: SandboxKind::Restricted,
            read: vec![Path::new("/").to_path_buf()],
            write: vec![dir.clone()],
            deny: Vec::new(),
            carve_outs: Vec::new(),
            deny_sensitive_files: true,
            network: NetworkPolicy::Block,
            deny_groups: Vec::new(),
            deny_scan_roots: Vec::new(),
        };
        let mut cmd = SandboxCommand::new(OsString::from("/bin/sh"), vec![OsString::from("-c"), OsString::from("echo hi")]);
        cmd.env.push((OsString::from(TRANSPORT_ENV_KEY), OsString::from("stale")));
        cmd.env.push((OsString::from("KEEP_ME"), OsString::from("1")));

        let wrapped = prepare_command_with_helper(cmd, &policy, &dir, &dir, &fake_helper)
            .expect("wrap with helper");
        assert_eq!(wrapped.program, fake_helper.as_os_str());
        assert!(wrapped.args.is_empty());
        assert!(wrapped.env.iter().any(|(k, v)| k == "KEEP_ME" && v == "1"));
        let transport_entries: Vec<_> = wrapped
            .env
            .iter()
            .filter(|(k, _)| k == TRANSPORT_ENV_KEY)
            .collect();
        assert_eq!(transport_entries.len(), 1);
        let decoded = decode_request(transport_entries[0].1.to_str().unwrap()).expect("decode");
        assert_eq!(decoded.program, "/bin/sh");
        assert_eq!(decoded.network_mode, LinuxLandlockNetworkMode::Block);
        assert_eq!(decoded.writable_roots.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
