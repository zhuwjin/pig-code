//! Linux Landlock + seccomp-BPF degraded sandbox helper.
//!
//! Used only when Bubblewrap (`bwrap`) is unavailable on the host and the user
//! explicitly opted into `[sandbox] allow_degraded = true`.
//!
//! On non-Linux targets this is a stub so `cargo build --all-targets` succeeds
//! everywhere without compiling Linux kernel syscalls.

fn main() {
    #[cfg(target_os = "linux")]
    {
        std::process::exit(pig_core::linux_sandbox_helper_main());
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("pig-linux-sandbox is only supported on Linux");
        std::process::exit(125);
    }
}
