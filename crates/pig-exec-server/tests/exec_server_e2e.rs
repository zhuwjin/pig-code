use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use pig_core::agents_md_with_env;
use pig_core::config::WorkspaceTrust;
use pig_core::git::git_info_with_env;
use pig_core::job::{SandboxProfile, SessionToolState};
use pig_core::tool::{APPLY_PATCH_TOOL, ChangeTracker, EXEC_COMMAND_TOOL, ToolContext};
use pig_exec_server::ExecServerClient;
use pig_protocol::AppConfig;
use pig_provider::ToolCall;
use serde_json::json;

fn temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Minimal valid 1x1 red PNG for testing `ReadMediaFile` over `pig-exec-server`.
const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

#[tokio::test]
async fn real_pig_exec_server_drives_full_tool_suite_diff_revert_git_and_trust_isolation() {
    let workspace = temp_dir("pig-exec-server-e2e");
    let host_data_dir = temp_dir("pig-exec-server-host-data");

    // Seed workspace AGENTS.md, PNG media fixture, and a git repository.
    std::fs::write(
        workspace.join("AGENTS.md"),
        "Remote workspace coding rules: keep modules focused.\n",
    )
    .expect("write AGENTS.md");
    std::fs::write(workspace.join("pixel.png"), PNG_1X1).expect("write png");
    let _ = std::process::Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(&workspace)
        .output();
    let _ = std::process::Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(&workspace)
        .output();
    let _ = std::process::Command::new("git")
        .args(["config", "user.name", "Pig Test"])
        .current_dir(&workspace)
        .output();
    let _ = std::process::Command::new("git")
        .args(["add", "AGENTS.md"])
        .current_dir(&workspace)
        .output();
    let _ = std::process::Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(&workspace)
        .output();

    // Spawn the real standalone `pig-exec-server` binary over stdio JSON-RPC.
    // Pass `--no-sandbox` in headless CI/Windows test environments where interactive
    // desktop AppContainer tokens are unavailable, and verify it truthfully reports
    // `supports_sandbox == false` while failing closed if `require_sandbox` is requested.
    let bin = env!("CARGO_BIN_EXE_pig-exec-server");
    let client = ExecServerClient::spawn_local_binary_with_args(bin, &["--no-sandbox"], "e2e-stdio")
        .expect("spawn pig-exec-server and complete env.hello handshake");
    assert!(
        client.capabilities().supports_exec_server_rpc,
        "env.hello must advertise supports_exec_server_rpc=true"
    );
    assert!(
        !client.capabilities().supports_sandbox,
        "--no-sandbox must truthfully report supports_sandbox=false"
    );

    let env = client.into_environment();
    assert!(!env.is_local());
    assert_eq!(env.env_id(), "exec-server:e2e-stdio");

    // 1. WorkspaceTrust isolation: trusting ("local", workspace) MUST NOT admit ("exec-server:e2e-stdio", workspace).
    let mut cfg = AppConfig::default();
    cfg.security.trusted_projects.push(
        workspace
            .canonicalize()
            .unwrap_or_else(|_| workspace.clone())
            .display()
            .to_string(),
    );
    let local_trust = WorkspaceTrust::for_config(Some(&cfg), &workspace);
    assert!(local_trust.admits(&workspace));
    assert!(!local_trust.admits_in_env(&env.env_id(), &workspace));
    let remote_trust = WorkspaceTrust::for_config_in_env(Some(&cfg), &env.env_id(), &workspace);
    assert!(
        !remote_trust.is_trusted(),
        "remote environment must stay untrusted unless explicitly trusted for its env_id"
    );

    // 2. Remote AGENTS.md discovery & Git inspection via ExecutionEnvironment.
    let agents_prompt = agents_md_with_env(&env, &host_data_dir, &workspace);
    assert!(
        agents_prompt.contains("Remote workspace coding rules"),
        "expected remote AGENTS.md content, got: {agents_prompt}"
    );
    let (branch, _) = git_info_with_env(&env, &workspace);
    assert!(
        branch.is_some(),
        "git_info_with_env should resolve branch over pig-exec-server"
    );

    let state = SessionToolState::for_test().with_environment(env.clone());
    let mut tracker = ChangeTracker::default();

    // 3. Write -> Read -> Edit
    let (out, is_err, ..) = pig_core::tool::execute(
        &ToolCall {
            id: "1".into(),
            name: "Write".into(),
            arguments: json!({
                "path": "src/app.txt",
                "content": "line one\nline two\nline three\n"
            })
            .to_string(),
        },
        ToolContext {
            cwd: &workspace,
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: SandboxProfile::WorkspaceWrite,
            additional_permissions: Default::default(),
        },
    )
    .await;
    assert!(!is_err, "Write failed: {out}");

    let (out, is_err, ..) = pig_core::tool::execute(
        &ToolCall {
            id: "2".into(),
            name: "Read".into(),
            arguments: json!({ "path": "src/app.txt" }).to_string(),
        },
        ToolContext {
            cwd: &workspace,
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: SandboxProfile::WorkspaceWrite,
            additional_permissions: Default::default(),
        },
    )
    .await;
    assert!(!is_err, "Read failed: {out}");
    assert!(out.contains("line two"), "{out}");

    let (out, is_err, ..) = pig_core::tool::execute(
        &ToolCall {
            id: "3".into(),
            name: "Edit".into(),
            arguments: json!({
                "path": "src/app.txt",
                "old_string": "line two",
                "new_string": "line TWO updated"
            })
            .to_string(),
        },
        ToolContext {
            cwd: &workspace,
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: SandboxProfile::WorkspaceWrite,
            additional_permissions: Default::default(),
        },
    )
    .await;
    assert!(!is_err, "Edit failed: {out}");

    // 4. ApplyPatch (update existing file + add a second file)
    let patch = "\
*** Begin Patch
*** Update File: src/app.txt
@@
 line one
-line TWO updated
+line TWO patched
 line three
*** Add File: src/extra.txt
+hello from patch
*** End Patch";
    let (out, is_err, ..) = pig_core::tool::execute(
        &ToolCall {
            id: "4".into(),
            name: APPLY_PATCH_TOOL.into(),
            arguments: json!({ "patch": patch }).to_string(),
        },
        ToolContext {
            cwd: &workspace,
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: SandboxProfile::WorkspaceWrite,
            additional_permissions: Default::default(),
        },
    )
    .await;
    assert!(!is_err, "ApplyPatch failed: {out}");

    // 5. Glob & Grep across remote ExecutionEnvironment
    let (out, is_err, ..) = pig_core::tool::execute(
        &ToolCall {
            id: "5".into(),
            name: "Glob".into(),
            arguments: json!({ "pattern": "**/*.txt" }).to_string(),
        },
        ToolContext {
            cwd: &workspace,
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: SandboxProfile::WorkspaceWrite,
            additional_permissions: Default::default(),
        },
    )
    .await;
    assert!(!is_err, "Glob failed: {out}");
    assert!(out.contains("src/app.txt"), "{out}");
    assert!(out.contains("src/extra.txt"), "{out}");

    let (out, is_err, ..) = pig_core::tool::execute(
        &ToolCall {
            id: "6".into(),
            name: "Grep".into(),
            arguments: json!({ "pattern": "TWO patched" }).to_string(),
        },
        ToolContext {
            cwd: &workspace,
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: SandboxProfile::WorkspaceWrite,
            additional_permissions: Default::default(),
        },
    )
    .await;
    assert!(!is_err, "Grep failed: {out}");
    assert!(out.contains("src/app.txt"), "{out}");
    assert!(out.contains("line TWO patched"), "{out}");

    // 6. ReadMediaFile (1x1 PNG over remote bounded FS)
    let (out, is_err, _changes, _edit, media) = pig_core::tool::execute(
        &ToolCall {
            id: "7".into(),
            name: "ReadMediaFile".into(),
            arguments: json!({ "path": "pixel.png" }).to_string(),
        },
        ToolContext {
            cwd: &workspace,
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: SandboxProfile::WorkspaceWrite,
            additional_permissions: Default::default(),
        },
    )
    .await;
    assert!(!is_err, "ReadMediaFile failed: {out}");
    assert_eq!(media.images.len(), 1);

    // 7. ExecCommand over pig-exec-server
    let (out, is_err, ..) = pig_core::tool::execute(
        &ToolCall {
            id: "8".into(),
            name: EXEC_COMMAND_TOOL.into(),
            arguments: json!({ "command": "echo EXEC_SERVER_OK" }).to_string(),
        },
        ToolContext {
            cwd: &workspace,
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: SandboxProfile::WorkspaceWrite,
            additional_permissions: Default::default(),
        },
    )
    .await;
    assert!(!is_err, "ExecCommand failed: {out}");
    assert!(out.contains("EXEC_SERVER_OK"), "{out}");

    // 8. ChangeTracker diff + revert via remote FS
    let turn_changes = tracker.take_turn_changes_with_fs(env.fs.as_ref(), &workspace);
    assert!(
        turn_changes.iter().any(|c| c.path == "src/app.txt"),
        "expected src/app.txt in turn changes: {:?}",
        turn_changes
    );
    let extra_full = env
        .fs
        .canonicalize(&workspace.join("src/extra.txt"))
        .expect("canonical extra.txt");
    tracker
        .revert_with_fs(env.fs.as_ref(), &extra_full)
        .expect("revert newly created file over remote FS");
    assert!(
        !env.fs.exists(&extra_full),
        "reverted newly created file must be removed on remote FS"
    );

    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_dir_all(&host_data_dir);
}

#[tokio::test]
async fn exec_server_fails_closed_when_sandbox_is_required_but_unavailable() {
    let handler = pig_exec_server::ExecServerHandler::with_sandbox(false);
    let resp = handler
        .handle_request(pig_exec_server::protocol::RpcRequest {
            id: 42,
            method: "process.run_foreground".to_string(),
            params: json!({
                "workspace": "/tmp",
                "workdir": "/tmp",
                "command": "echo should-not-run",
                "timeout_ms": 5000,
                "sandbox_profile": "workspace_write",
                "require_sandbox": true
            }),
        })
        .await;
    let err = resp
        .error
        .expect("must fail closed with ERR_SANDBOX_UNAVAILABLE");
    assert_eq!(err.code, pig_exec_server::protocol::ERR_SANDBOX_UNAVAILABLE);
    assert!(err.message.contains("unavailable"));
}
