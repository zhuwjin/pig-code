use std::fs;
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn production_sources(workspace: &Path) -> Vec<(String, String)> {
    fn visit(workspace: &Path, directory: &Path, output: &mut Vec<(String, String)>) {
        for entry in fs::read_dir(directory).expect("read source directory") {
            let path = entry.expect("source entry").path();
            if path.is_dir() {
                if !matches!(
                    path.file_name().and_then(|name| name.to_str()),
                    Some("tests" | "mock")
                ) {
                    visit(workspace, &path, output);
                }
                continue;
            }
            if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
                continue;
            }
            let file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if file_name == "tests.rs"
                || file_name.ends_with("_tests.rs")
                || file_name.ends_with("_test.rs")
            {
                continue;
            }
            let relative = path
                .strip_prefix(workspace)
                .expect("workspace-relative source")
                .to_string_lossy()
                .replace('\\', "/");
            let source = fs::read_to_string(&path).expect("read Rust source");
            let production = source
                .split("\n#[cfg(test)]")
                .next()
                .unwrap_or_default()
                .to_string();
            output.push((relative, production));
        }
    }
    let mut sources = Vec::new();
    for crate_name in ["pig-core", "pig-provider"] {
        let root = workspace.join("crates").join(crate_name).join("src");
        visit(workspace, &root, &mut sources);
    }
    sources
}

fn core_production_sources(workspace: &Path) -> Vec<(String, String)> {
    production_sources(workspace)
        .into_iter()
        .filter_map(|(path, source)| {
            path.strip_prefix("crates/pig-core/src/")
                .map(|path| (path.to_string(), source))
        })
        .collect()
}

#[test]
fn native_sdk_version_is_exact_for_nsh_builds() {
    let workspace = workspace_root();
    let manifest: toml::Value = fs::read_to_string(workspace.join("crates/pig-core/Cargo.toml"))
        .expect("read pig-core manifest")
        .parse()
        .expect("parse pig-core manifest");
    let version = manifest["target"]["cfg(windows)"]["dependencies"]["mxc-sdk"]
        .as_str()
        .expect("Windows MXC dependency version");
    assert!(
        version.starts_with('='),
        "NSH generated builds need an exact MXC version, got {version}"
    );
}

#[test]
fn legacy_execute_control_plane_stays_removed() {
    let workspace = workspace_root();
    for path in [
        "crates/pig-core/src/agent/execution.rs",
        "crates/pig-core/src/agent/backend.rs",
        "crates/pig-core/src/agent/ipc.rs",
    ] {
        let source =
            fs::read_to_string(workspace.join(path)).expect("read execution control source");
        for forbidden in [
            "fn execute(",
            ".execute(",
            "execute_reserved",
            "execute_inner",
            "AgentExecutionActivation::Resume",
        ] {
            assert!(
                !source.contains(forbidden),
                "legacy execute-only control returned in {path}: {forbidden}"
            );
        }
    }
}

#[test]
fn production_tools_cannot_bypass_the_permission_gate() {
    let workspace = workspace_root();
    for (path, source) in core_production_sources(&workspace) {
        if path == "session/gate.rs" {
            continue;
        }
        for forbidden in [
            "tool::execute(",
            "tool::execute_with_extra(",
            "crate::tool::execute(",
            "crate::tool::execute_with_extra(",
        ] {
            assert!(
                !source.contains(forbidden),
                "{path} bypasses the permission gate with {forbidden}"
            );
        }
    }
}

#[test]
fn session_has_no_backend_or_provider_special_cases() {
    let workspace = workspace_root();
    for (path, source) in core_production_sources(&workspace) {
        if !path.starts_with("session/") {
            continue;
        }
        for forbidden in [
            "IpcAgentExecutionHandle",
            "ApiFormat::",
            "provider_id ==",
            "provider_id.starts_with",
        ] {
            assert!(
                !source.contains(forbidden),
                "{path} contains a backend/provider special case: {forbidden}"
            );
        }
    }
}

#[test]
fn domain_modules_cannot_own_runtime_control_state() {
    let workspace = workspace_root();
    for (path, source) in core_production_sources(&workspace) {
        if !(path.starts_with("plugins/")
            || path.starts_with("hooks/")
            || path == "tool.rs"
            || path.starts_with("tool/"))
        {
            continue;
        }
        for forbidden in ["AgentRuntime", "RuntimeState", "ExecutionTable"] {
            assert!(
                !source.contains(forbidden),
                "{path} owns or mutates runtime control state through {forbidden}"
            );
        }
    }
}

#[test]
fn runtime_command_capacity_is_bounded() {
    let workspace = workspace_root();
    for (path, source) in core_production_sources(&workspace) {
        if !path.starts_with("agent/runtime/") {
            continue;
        }
        assert!(
            !source.contains("mpsc::unbounded_channel"),
            "{path} introduces an unbounded runtime command queue"
        );
    }
    let control =
        fs::read_to_string(workspace.join("crates/pig-core/src/agent/runtime/control.rs"))
            .expect("runtime control source");
    assert!(
        control.contains("mpsc::channel(256)"),
        "the runtime must have an explicit command capacity"
    );
}

#[test]
fn catalog_recovery_uses_the_runtime_authority() {
    let workspace = workspace_root();
    let source = fs::read_to_string(workspace.join("crates/pig-core/src/session/catalog.rs"))
        .expect("catalog source");
    assert!(source.contains("runtime_snapshot()"));
    assert!(!source.contains("std::fs::read_dir"));
    assert!(!source.contains("read_agent("));
    assert!(!source.contains("recover_lost_child("));
}

#[test]
fn provider_event_queues_are_bounded_in_production() {
    let workspace = workspace_root();
    let mut checked = 0;
    for (path, source) in production_sources(&workspace) {
        if !path.starts_with("crates/pig-provider/src/") {
            continue;
        }
        checked += 1;
        assert!(
            !source.contains("mpsc::unbounded_channel")
                && !source.contains("async_channel::unbounded"),
            "{path} introduces an unbounded provider event queue"
        );
    }
    assert!(checked > 0, "provider production sources must be scanned");
}

#[test]
fn task_notification_failures_are_observable() {
    let workspace = workspace_root();
    for (path, source) in core_production_sources(&workspace) {
        if path.starts_with("task/") {
            for forbidden in [
                "let _ = self.task_notify.send_blocking",
                "let _ = self.state.task_notify.send_blocking",
                "let _ = state.task_notify.send_blocking",
                "let _ = notify.send_blocking",
            ] {
                assert!(
                    !source.contains(forbidden),
                    "{path} silently ignores task notification failure"
                );
            }
        }
    }
}

#[test]
fn durable_history_has_a_shared_non_destructive_quota() {
    let workspace = workspace_root();
    for path in [
        "crates/pig-core/src/rollout/mod.rs",
        "crates/pig-core/src/agent/records/conversation.rs",
        "crates/pig-core/src/session/persistence.rs",
    ] {
        let source = fs::read_to_string(workspace.join(path)).expect("history source");
        assert!(
            source.contains("HistoryLimitExceeded")
                || source.contains("ensure_history_capacity")
                || source.contains("durable_history_failure"),
            "{path} must participate in the bounded-history contract"
        );
    }
}

#[test]
fn session_layer_is_agnostic_to_concrete_execution_backends() {
    let workspace = workspace_root();
    let mut scanned = 0;
    for (path, source) in core_production_sources(&workspace) {
        if !path.starts_with("session/") {
            continue;
        }
        scanned += 1;
        for forbidden in [
            "DockerEnv",
            "WslEnv",
            "SshEnv",
            "ShellTransport",
            "pig_exec_server",
        ] {
            assert!(
                !source.contains(forbidden),
                "{path} must interact with ExecutionEnvironment traits/capabilities rather than concrete backend `{forbidden}`"
            );
        }
    }
    assert!(scanned > 0, "session production sources must be scanned");
}
