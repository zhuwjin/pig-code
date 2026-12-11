//! Real Win32 contract tests for the Windows Restricted Token + Low Integrity
//! degraded sandbox backend (`pig-windows-sandbox.exe`, backend=`restricted-token`).
//!
//! Runs on standard Windows 10/11 hosts and GitHub `windows-latest` runners
//! without requiring MXC (PSEC), administrator privileges, or extra accounts.

#[cfg(target_os = "windows")]
mod windows_tests {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "pig-win-restricted-test-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test temp dir");
        dunce::canonicalize(&dir).expect("canonicalize test dir")
    }

    fn helper_bin() -> &'static str {
        env!("CARGO_BIN_EXE_pig-windows-sandbox")
    }

    fn run_restricted(
        workdir: &Path,
        writable_roots: &[&Path],
        network_allow: bool,
        program: &str,
        args: &[&str],
    ) -> Output {
        use pig_core::job::{SandboxAccess, SandboxEntry, SandboxPath, SandboxSpecialPath};

        let mut entries = vec![SandboxEntry {
            path: SandboxPath::Special {
                value: SandboxSpecialPath::Root,
            },
            access: SandboxAccess::Read,
            missing_path_behavior: None,
        }];
        for root in writable_roots {
            entries.push(SandboxEntry {
                path: SandboxPath::Path {
                    path: root.to_path_buf(),
                },
                access: SandboxAccess::Write,
                missing_path_behavior: None,
            });
        }
        let payload = serde_json::json!({
            "version": 6,
            "backend": "restricted-token",
            "program": program,
            "args": args,
            "working_directory": workdir.to_string_lossy(),
            "kind": "restricted",
            "entries": entries,
            "deny_sensitive_files": false,
            "network_allow": network_allow,
            "deny_groups": [],
            "credential_dirs": [],
            "deny_scan_roots": [workdir.to_string_lossy()],
        })
        .to_string();

        let mut cmd = Command::new(helper_bin());
        cmd.env("PIGCODE_SANDBOX_LAUNCH_COUNT", "1")
            .env("PIGCODE_SANDBOX_LAUNCH_BYTES", payload.len().to_string())
            .env("PIGCODE_SANDBOX_LAUNCH_0", &payload);
        cmd.output().expect("spawn pig-windows-sandbox")
    }

    #[test]
    fn read_only_denies_writes_and_deletes_while_allowing_reads_and_nul() {
        let root = temp_root("readonly");
        let workspace = root.join("workspace");
        let outside = root.join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(workspace.join("seed.txt"), "hello-restricted").unwrap();
        std::fs::write(outside.join("victim.txt"), "keep-me").unwrap();

        let ok = run_restricted(
            &workspace,
            &[],
            true,
            "cmd.exe",
            &["/C", "type seed.txt && echo ok > NUL"],
        );
        assert!(
            ok.status.success(),
            "ReadOnly read + NUL should succeed: stdout={} stderr={}",
            String::from_utf8_lossy(&ok.stdout),
            String::from_utf8_lossy(&ok.stderr)
        );
        assert!(String::from_utf8_lossy(&ok.stdout).contains("hello-restricted"));

        // Writing inside workspace fails under ReadOnly.
        let write_in = run_restricted(
            &workspace,
            &[],
            true,
            "cmd.exe",
            &["/C", "echo nope > blocked.txt"],
        );
        assert!(!write_in.status.success(), "ReadOnly must deny workspace write");
        assert!(!workspace.join("blocked.txt").exists());

        // Deleting a file outside workspace via `cmd /C del` fails under ReadOnly.
        let del_out = run_restricted(
            &workspace,
            &[],
            true,
            "cmd.exe",
            &["/C", &format!("del /F /Q \"{}\"", outside.join("victim.txt").display())],
        );
        assert!(
            outside.join("victim.txt").exists(),
            "ReadOnly must block outside deletion (status={:?} stderr={})",
            del_out.status,
            String::from_utf8_lossy(&del_out.stderr)
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_write_confines_writes_deletes_temp_and_metadata_carve_outs() {
        let root = temp_root("workspace-write");
        let workspace = root.join("workspace");
        let pigcode_dir = workspace.join(".pigcode");
        let outside = root.join("outside");
        std::fs::create_dir_all(&pigcode_dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("protected.txt"), "do-not-delete").unwrap();

        // 1. Writes inside workspace and private %TEMP% succeed, and private %TEMP% is isolated.
        let ok = run_restricted(
            &workspace,
            &[&workspace],
            true,
            "cmd.exe",
            &[
                "/C",
                "echo inside-ok > created.txt && echo tmp-ok > %TEMP%\\scratch.txt && echo %TEMP%",
            ],
        );
        assert!(
            ok.status.success(),
            "WorkspaceWrite should allow workspace & private temp writes: stdout={} stderr={}",
            String::from_utf8_lossy(&ok.stdout),
            String::from_utf8_lossy(&ok.stderr)
        );
        assert!(workspace.join("created.txt").exists());
        let reported_temp = String::from_utf8_lossy(&ok.stdout).trim().to_string();
        assert!(
            reported_temp.contains("pig-sandbox-tmp-"),
            "expected isolated private temp dir, got: {reported_temp}"
        );
        assert!(
            !Path::new(&reported_temp).exists(),
            "private temp dir must be cleaned up on helper exit: {reported_temp}"
        );

        // 2. Host can still open files inside workspace with GENERIC_ALL (FILE_DELETE_CHILD deny
        //    must stay container-inherited only, never falling onto files).
        let host_open = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(workspace.join("created.txt"));
        assert!(
            host_open.is_ok(),
            "host must keep full read/write access to workspace files: {:?}",
            host_open.err()
        );

        // 3. Writing outside workspace fails.
        let write_out = run_restricted(
            &workspace,
            &[&workspace],
            true,
            "cmd.exe",
            &[
                "/C",
                &format!("echo escaped > \"{}\"", outside.join("escape.txt").display()),
            ],
        );
        assert!(!write_out.status.success(), "must block writes outside workspace");
        assert!(!outside.join("escape.txt").exists());

        // 4. Deleting outside workspace via `cmd /C del` fails.
        let _del_out = run_restricted(
            &workspace,
            &[&workspace],
            true,
            "cmd.exe",
            &[
                "/C",
                &format!("del /F /Q \"{}\"", outside.join("protected.txt").display()),
            ],
        );
        assert!(
            outside.join("protected.txt").exists(),
            "WorkspaceWrite must block deleting files outside workspace"
        );

        // 5. Workspace metadata carve-out (`.pigcode`) is write-protected against the child.
        let write_meta = run_restricted(
            &workspace,
            &[&workspace],
            true,
            "cmd.exe",
            &["/C", "echo tampered > .pigcode\\tamper.toml"],
        );
        assert!(
            !write_meta.status.success(),
            "WorkspaceWrite must protect .pigcode metadata carve-out"
        );
        assert!(!pigcode_dir.join("tamper.toml").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cross_workspace_isolation_blocks_writing_and_deleting_another_granted_root() {
        let root = temp_root("cross-workspace");
        let ws_a = root.join("ws-a");
        let ws_b = root.join("ws-b");
        std::fs::create_dir_all(&ws_a).unwrap();
        std::fs::create_dir_all(&ws_b).unwrap();

        // Provision standing Low-IL + capability SID grants on BOTH ws_a and ws_b.
        let seed_b = run_restricted(
            &ws_b,
            &[&ws_b],
            true,
            "cmd.exe",
            &["/C", "echo secret-b > b-file.txt"],
        );
        assert!(
            seed_b.status.success(),
            "seeding ws_b failed: {}",
            String::from_utf8_lossy(&seed_b.stderr)
        );
        assert!(ws_b.join("b-file.txt").exists());

        // Confined process for ws_a must NOT be able to write OR delete inside ws_b,
        // even though ws_b also carries a standing Low integrity label.
        let write_b = run_restricted(
            &ws_a,
            &[&ws_a],
            true,
            "cmd.exe",
            &[
                "/C",
                &format!("echo pwn > \"{}\"", ws_b.join("intrusion.txt").display()),
            ],
        );
        assert!(
            !write_b.status.success(),
            "ws_a token must not write into ws_b"
        );
        assert!(!ws_b.join("intrusion.txt").exists());

        let _del_b = run_restricted(
            &ws_a,
            &[&ws_a],
            true,
            "cmd.exe",
            &[
                "/C",
                &format!("del /F /Q \"{}\"", ws_b.join("b-file.txt").display()),
            ],
        );
        assert!(
            ws_b.join("b-file.txt").exists(),
            "ws_a token must NOT delete files inside another Low-IL granted root (ws_b)"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn network_block_fails_closed_on_restricted_token_backend() {
        let root = temp_root("net-block-fail-closed");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();

        let output = run_restricted(
            &workspace,
            &[&workspace],
            false,
            "cmd.exe",
            &["/C", "echo should-not-run"],
        );
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("cannot enforce network blocking"),
            "expected explicit fail-closed network error, got: {stderr}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn powershell_runs_piped_grandchild_commands_cleanly_under_restricted_token() {
        let root = temp_root("pwsh-pipes");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();

        let output = run_restricted(
            &workspace,
            &[&workspace],
            true,
            "powershell.exe",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$out = (cmd /c echo pipe-ok); Set-Content -Path 'piped.txt' -Value $out; Get-Content 'piped.txt'",
            ],
        );
        assert!(
            output.status.success(),
            "PowerShell grandchild pipe + write must succeed: status={:?} code={:?} (hex={:x}) stdout={} stderr={}",
            output.status,
            output.status.code(),
            output.status.code().unwrap_or(0) as u32,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("pipe-ok"));
        assert!(workspace.join("piped.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn helper_spawned_with_create_no_window_runs_powershell_cleanly() {
        use std::os::windows::process::CommandExt;
        use pig_core::job::{SandboxAccess, SandboxEntry, SandboxPath, SandboxSpecialPath};

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let root = temp_root("no-window");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();

        let entries = vec![
            SandboxEntry {
                path: SandboxPath::Special {
                    value: SandboxSpecialPath::Root,
                },
                access: SandboxAccess::Read,
                missing_path_behavior: None,
            },
            SandboxEntry {
                path: SandboxPath::Path {
                    path: workspace.clone(),
                },
                access: SandboxAccess::Write,
                missing_path_behavior: None,
            },
        ];
        let payload = serde_json::json!({
            "version": 6,
            "backend": "restricted-token",
            "program": "powershell.exe",
            "args": ["-NoProfile", "-NonInteractive", "-Command", "Write-Output 'no-window-ok'"],
            "working_directory": workspace.to_string_lossy(),
            "kind": "restricted",
            "entries": entries,
            "deny_sensitive_files": false,
            "network_allow": true,
            "deny_groups": [],
            "credential_dirs": [],
            "deny_scan_roots": [workspace.to_string_lossy()],
        })
        .to_string();

        let mut cmd = Command::new(helper_bin());
        cmd.creation_flags(CREATE_NO_WINDOW)
            .env("PIGCODE_SANDBOX_LAUNCH_COUNT", "1")
            .env("PIGCODE_SANDBOX_LAUNCH_BYTES", payload.len().to_string())
            .env("PIGCODE_SANDBOX_LAUNCH_0", &payload);
        let output = cmd.output().expect("spawn pig-windows-sandbox with CREATE_NO_WINDOW");
        assert!(
            output.status.success(),
            "CREATE_NO_WINDOW helper must still run PowerShell cleanly: status={:?} stdout={} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("no-window-ok"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn job_object_terminates_background_grandchild_when_parent_exits() {
        let root = temp_root("job-kill");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();

        // Spawn a detached long-lived background process, record its PID, and exit immediately.
        let output = run_restricted(
            &workspace,
            &[&workspace],
            true,
            "powershell.exe",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$p = Start-Process -FilePath 'cmd.exe' -ArgumentList '/C ping -n 30 127.0.0.1 > NUL' -PassThru -WindowStyle Hidden; Set-Content -Path 'child.pid' -Value $p.Id",
            ],
        );
        assert!(
            output.status.success(),
            "spawning background grandchild failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let pid_str = std::fs::read_to_string(workspace.join("child.pid"))
            .expect("read grandchild pid")
            .trim()
            .to_string();
        let pid: u32 = pid_str.parse().expect("parse grandchild pid");

        // Poll briefly for OS process table teardown after KILL_ON_JOB_CLOSE.
        let mut alive = true;
        for _ in 0..20 {
            let check = Command::new("tasklist")
                .args(["/FI", &format!("PID eq {pid}"), "/NH"])
                .output()
                .expect("run tasklist");
            let text = String::from_utf8_lossy(&check.stdout);
            if !text.contains(&pid_str) {
                alive = false;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(
            !alive,
            "KILL_ON_JOB_CLOSE Job Object must terminate background grandchild pid {pid}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
