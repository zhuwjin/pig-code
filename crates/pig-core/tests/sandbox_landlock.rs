//! Contract tests for the Linux Landlock + seccomp-BPF degraded sandbox helper
//! (`pig-linux-sandbox`).
//!
//! Runs the real helper binary on Linux hosts whose kernel supports Landlock
//! (Linux 5.13+), independent of whether Bubblewrap (`bwrap`) is installed.

#[cfg(target_os = "linux")]
mod linux_tests {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::sync::atomic::{AtomicU64, Ordering};

    const HELPER_ENV_KEY: &str = "PIG_LINUX_SANDBOX_REQUEST";
    const LAUNCHER_FAILURE_EXIT: i32 = 125;

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "pig-landlock-test-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test temp dir");
        dir
    }

    fn helper_bin() -> &'static str {
        env!("CARGO_BIN_EXE_pig-linux-sandbox")
    }

    fn kernel_supports_landlock() -> bool {
        // SYS_landlock_create_ruleset = 444, LANDLOCK_CREATE_RULESET_VERSION = 1.
        let rc = unsafe { libc::syscall(444, std::ptr::null::<libc::c_void>(), 0usize, 1u32) };
        rc >= 1
    }

    fn run_confined(
        workdir: &Path,
        writable_roots: &[&Path],
        network_mode: &str,
        shell_cmd: &str,
    ) -> Output {
        let payload = serde_json::json!({
            "version": 1,
            "program": "/bin/sh",
            "args": ["-c", shell_cmd],
            "workdir": workdir.to_str().expect("utf-8 workdir"),
            "kind": "restricted",
            "writable_roots": writable_roots
                .iter()
                .map(|p| p.to_str().expect("utf-8 root"))
                .collect::<Vec<_>>(),
            "network_mode": network_mode,
        });
        Command::new(helper_bin())
            .env(HELPER_ENV_KEY, payload.to_string())
            .output()
            .expect("spawn pig-linux-sandbox")
    }

    #[test]
    fn missing_or_invalid_request_fails_closed_with_launcher_exit_code() {
        let output = Command::new(helper_bin())
            .env_remove(HELPER_ENV_KEY)
            .output()
            .expect("spawn pig-linux-sandbox");
        assert_eq!(output.status.code(), Some(LAUNCHER_FAILURE_EXIT));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.starts_with("pig-linux-sandbox: "),
            "expected launcher prefix, got: {stderr}"
        );

        let bad_json = Command::new(helper_bin())
            .env(HELPER_ENV_KEY, "{not json")
            .output()
            .expect("spawn pig-linux-sandbox");
        assert_eq!(bad_json.status.code(), Some(LAUNCHER_FAILURE_EXIT));
        let bad_stderr = String::from_utf8_lossy(&bad_json.stderr);
        assert!(bad_stderr.starts_with("pig-linux-sandbox: "), "{bad_stderr}");
    }

    #[test]
    fn read_only_denies_writes_while_allowing_reads_and_dev_null() {
        if !kernel_supports_landlock() {
            eprintln!("skipping Landlock test: kernel does not support Landlock");
            return;
        }
        let root = temp_root("readonly");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("hello.txt"), "hello-landlock").unwrap();

        let ok = run_confined(
            &workspace,
            &[],
            "allow",
            "cat hello.txt && echo ok > /dev/null && test -z \"${PIG_LINUX_SANDBOX_REQUEST:-}\"",
        );
        assert!(
            ok.status.success(),
            "read + /dev/null + env scrub should succeed: stdout={} stderr={}",
            String::from_utf8_lossy(&ok.stdout),
            String::from_utf8_lossy(&ok.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&ok.stdout), "hello-landlock");

        let denied = run_confined(
            &workspace,
            &[],
            "allow",
            "echo nope > blocked.txt",
        );
        assert!(
            !denied.status.success(),
            "ReadOnly must block writes inside workspace"
        );
        assert!(!workspace.join("blocked.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_write_allows_authorized_roots_and_blocks_outside_writes() {
        if !kernel_supports_landlock() {
            eprintln!("skipping Landlock test: kernel does not support Landlock");
            return;
        }
        let root = temp_root("workspace-write");
        let workspace = root.join("workspace");
        let private_tmp = root.join("private-tmp");
        let outside = root.join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&private_tmp).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let allowed = run_confined(
            &workspace,
            &[&workspace, &private_tmp],
            "allow",
            &format!(
                "echo ok > inside.txt && echo tmp > {}/temp.txt",
                private_tmp.display()
            ),
        );
        assert!(
            allowed.status.success(),
            "WorkspaceWrite must allow workspace and private temp writes: stderr={}",
            String::from_utf8_lossy(&allowed.stderr)
        );
        assert!(workspace.join("inside.txt").exists());
        assert!(private_tmp.join("temp.txt").exists());

        let blocked = run_confined(
            &workspace,
            &[&workspace, &private_tmp],
            "allow",
            &format!("echo escaped > {}/escape.txt", outside.display()),
        );
        assert!(
            !blocked.status.success(),
            "WorkspaceWrite must block writes outside authorized roots"
        );
        assert!(!outside.join("escape.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn network_block_denies_inet_sockets_via_seccomp() {
        if !kernel_supports_landlock() {
            eprintln!("skipping Landlock test: kernel does not support Landlock");
            return;
        }
        if Command::new("python3").arg("--version").output().is_err() {
            eprintln!("skipping seccomp socket probe: python3 unavailable");
            return;
        }
        let root = temp_root("net-block");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();

        let output = run_confined(
            &workspace,
            &[],
            "block",
            "python3 -c 'import errno, socket, sys\ntry:\n  socket.socket(socket.AF_INET, socket.SOCK_STREAM)\n  sys.exit(2)\nexcept PermissionError:\n  sys.exit(0)\nexcept OSError as e:\n  sys.exit(0 if e.errno == errno.EPERM else 3)'",
        );
        assert!(
            output.status.success(),
            "seccomp block mode must reject AF_INET socket with EPERM: status={:?} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
