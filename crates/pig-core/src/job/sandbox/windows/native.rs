//! Native launch through Microsoft MXC's process security environment (PSEC).
//!
//! PSEC is the Windows tier: it enforces read, write and deny lists in the
//! kernel while leaving host ACLs alone, which is what `docs/WINDOWS_SANDBOX.md`
//! requires. Its contract is not enabled on every Windows build, so availability
//! is probed at run time (`availability::is_available`, plus
//! `BaseContainerRunner::supports_native_denied_paths` when the policy carries
//! denies) and never inferred from a build number. A host that fails the probe
//! fails closed: model Bash is not started unsandboxed.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::path::PathBuf;

use mxc_sdk::mxc_common::cmdline::CommandLineContext;
use mxc_sdk::mxc_common::cmdline::cmdline_from_argv_for_context;
use mxc_sdk::mxc_common::logger::Logger;
use mxc_sdk::mxc_common::logger::Mode;
use mxc_sdk::mxc_common::models::BaseProcessUiConfig;
use mxc_sdk::mxc_common::models::ClipboardPolicy;
use mxc_sdk::mxc_common::models::ContainerPolicy;
use mxc_sdk::mxc_common::models::ExecutionRequest;
use mxc_sdk::mxc_common::models::FallbackPolicy;
use mxc_sdk::mxc_common::models::LifecycleConfig;
use mxc_sdk::mxc_common::models::NetworkAction;
use mxc_sdk::mxc_common::models::NetworkCidr;
use mxc_sdk::mxc_common::models::NetworkEgressPolicy;
use mxc_sdk::mxc_common::models::NetworkIngressPolicy;
use mxc_sdk::mxc_common::models::NetworkPeer;
use mxc_sdk::mxc_common::models::NetworkPort;
use mxc_sdk::mxc_common::models::NetworkProtocol;
use mxc_sdk::mxc_common::models::NetworkRule;
use mxc_sdk::mxc_common::models::UiPolicy;
use mxc_sdk::mxc_common::sandbox_process::SandboxBackend;
use mxc_sdk::mxc_common::sandbox_process::StdioMode;
use mxc_sdk::process_container_common::base_container_runner::BaseContainerRunner;

use super::policy::LaunchPlan;

/// Whether the host can create a native process security environment.
pub(crate) fn process_security_environment_usable() -> bool {
    super::availability::is_available()
}

/// Whether the host's PSEC can enforce concrete denied paths.
pub(crate) fn deny_paths_supported() -> bool {
    BaseContainerRunner::supports_native_denied_paths()
}

/// Launch the workload behind the sandbox and return its exit code.
pub(crate) fn launch(plan: &LaunchPlan, env: &BTreeMap<String, String>) -> Result<i32, String> {
    ensure_available(plan)?;
    let execution = build_request(plan, env)?;
    launch_with_process_security_environment(&execution)
}

/// Fail closed with an English reason when the host cannot run the sandbox.
fn ensure_available(plan: &LaunchPlan) -> Result<(), String> {
    if !process_security_environment_usable() {
        return Err(
            "this Windows build cannot create a process security environment, so the command \
             cannot be sandboxed; refusing to run it unsandboxed (see docs/WINDOWS_SANDBOX.md)"
                .to_string(),
        );
    }
    if !plan.denied_paths.is_empty() && !deny_paths_supported() {
        return Err(
            "this Windows build's process security environment cannot enforce denied paths, \
             which the sensitive-file policy requires; refusing to run the command unsandboxed"
                .to_string(),
        );
    }
    Ok(())
}

fn build_request(
    plan: &LaunchPlan,
    env: &BTreeMap<String, String>,
) -> Result<ExecutionRequest, String> {
    let mut argv = Vec::with_capacity(plan.args.len() + 1);
    argv.push(plan.program.clone());
    argv.extend(plan.args.iter().cloned());
    let script_code =
        cmdline_from_argv_for_context(&argv, CommandLineContext::WindowsCreateProcess)
            .map_err(|error| format!("cannot build the sandboxed command line: {error}"))?;
    let working_directory = unicode_path(&plan.working_directory)?;
    // Network policy:
    // - `network_proxy_port = Some(port)`: deny all egress by default and allow
    //   only TCP connections to `127.0.0.1:<port>` (embedded domain proxy), with
    //   host loopback enabled on ingress for return traffic.
    // - `network_allow = true`: allow both directions.
    // - otherwise (`Block`): deny both directions including host loopback.
    let (network_egress, network_ingress) = if let Some(proxy_port) = plan.network_proxy_port {
        (
            NetworkEgressPolicy {
                default: NetworkAction::Deny,
                allow: vec![NetworkRule {
                    to: vec![NetworkPeer {
                        cidr: NetworkCidr {
                            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                            prefix_length: 32,
                        },
                        except: Vec::new(),
                    }],
                    ports: vec![NetworkPort {
                        protocol: NetworkProtocol::Tcp,
                        port: Some(proxy_port),
                        end_port: None,
                    }],
                }],
                deny: Vec::new(),
            },
            NetworkIngressPolicy {
                default: NetworkAction::Deny,
                host_loopback: NetworkAction::Allow,
            },
        )
    } else if plan.network_allow {
        (
            NetworkEgressPolicy {
                default: NetworkAction::Allow,
                ..Default::default()
            },
            NetworkIngressPolicy {
                default: NetworkAction::Allow,
                host_loopback: NetworkAction::Allow,
            },
        )
    } else {
        (
            NetworkEgressPolicy {
                default: NetworkAction::Deny,
                ..Default::default()
            },
            NetworkIngressPolicy {
                default: NetworkAction::Deny,
                host_loopback: NetworkAction::Deny,
            },
        )
    };
    // The parent's environment, passed verbatim (plus sandbox-only Git overrides
    // when `~/.config` is denied so `git` does not spam `Permission denied`
    // probing `$HOME/.config/git/{ignore,attributes}`). `None` would let the
    // backend substitute its own default block, which is not what a model
    // command sees; an empty list is rejected by the Windows process container.
    let effective_env = apply_sandbox_git_env(plan, env);
    let env: Vec<String> = effective_env
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();

    Ok(ExecutionRequest {
        container_id: container_name(),
        env: (!env.is_empty()).then_some(env),
        script_code,
        working_directory,
        // 0 = wait for the workload; the pig-core task registry owns timeouts
        // and cancellation, and a second timer here would race it.
        script_timeout: 0,
        policy: normalize_policy(ContainerPolicy {
            capabilities: vec!["registryRead".to_string()],
            readwrite_paths: unicode_paths(&plan.readwrite_paths)?,
            readonly_paths: unicode_paths(&plan.all_readonly_paths())?,
            denied_paths: unicode_paths(&plan.denied_paths)?,
            // This backend never mutates host ACLs; a host that would need the
            // DACL fallback fails closed instead.
            fallback: FallbackPolicy {
                allow_dacl_mutation: false,
            },
            network_egress: Some(network_egress),
            network_ingress: Some(network_ingress),
            network_specified: true,
            network_mode_specified: true,
            // PowerShell/cmd need Win32k while their DLLs start; clipboard,
            // input injection and desktop control stay restricted.
            ui: UiPolicy {
                disable: false,
                clipboard: ClipboardPolicy::None,
                injection: false,
            },
            base_process_ui: BaseProcessUiConfig {
                isolation: "desktop".to_string(),
                ..Default::default()
            },
            ..Default::default()
        })?,
        lifecycle: LifecycleConfig {
            destroy_on_exit: true,
            preserve_policy: false,
        },
        ..Default::default()
    })
}

/// Merge aliases that resolve to the same object before the policy reaches MXC.
///
/// The metadata carve-outs make this matter: a workspace directory can be
/// reachable through two spellings (a junction, a differently-cased path), and
/// MXC resolves a same-object conflict by tightening both entries to the most
/// restrictive intent. Without this call a read-write grant and a read-only
/// carve-out for the same object reach the backend as independent entries whose
/// order decides the outcome. It also fails the launch when a path cannot be
/// inspected at all while denied entries are present, which is what we want.
fn normalize_policy(policy: ContainerPolicy) -> Result<ContainerPolicy, String> {
    let mut logger = Logger::new(Mode::Buffer);
    mxc_sdk::mxc_common::filesystem_object::normalize_object_conflicts(&policy, &mut logger)
        .map_err(|error| format!("the sandbox policy could not be normalized: {error}"))?
        .map_or(Ok(policy), Ok)
}

fn user_config_git_denied(plan: &LaunchPlan) -> bool {
    let Some(profile) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    else {
        return false;
    };
    let git_config_dir = PathBuf::from(profile).join(".config").join("git");
    plan.denied_paths
        .iter()
        .any(|denied| super::super::model::within(&git_config_dir, denied))
}

/// When the sandbox denies `~/.config`, tell Git via `GIT_CONFIG_COUNT` to skip
/// probing `$XDG_CONFIG_HOME/git/{ignore,attributes}` (empty value disables the
/// default probe per git-config(1)) while keeping `~/.gitconfig` intact.
fn apply_sandbox_git_env(
    plan: &LaunchPlan,
    env: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut out = env.clone();
    if !user_config_git_denied(plan) {
        return out;
    }
    let count_key = out
        .keys()
        .find(|k| k.eq_ignore_ascii_case("GIT_CONFIG_COUNT"))
        .cloned();
    let mut cfg_count: usize = count_key
        .as_deref()
        .and_then(|k| out.get(k))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    let existing_keys: Vec<String> = (0..cfg_count)
        .filter_map(|idx| {
            let needle = format!("GIT_CONFIG_KEY_{idx}");
            out.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&needle))
                .map(|(_, v)| v.to_ascii_lowercase())
        })
        .collect();
    for key in ["core.excludesFile", "core.attributesFile"] {
        if existing_keys.iter().any(|k| k == &key.to_ascii_lowercase()) {
            continue;
        }
        out.insert(format!("GIT_CONFIG_KEY_{cfg_count}"), key.to_string());
        out.insert(format!("GIT_CONFIG_VALUE_{cfg_count}"), String::new());
        cfg_count += 1;
    }
    let final_count_key = count_key.unwrap_or_else(|| "GIT_CONFIG_COUNT".to_string());
    out.insert(final_count_key, cfg_count.to_string());
    out
}

fn launch_with_process_security_environment(request: &ExecutionRequest) -> Result<i32, String> {
    let mut logger = Logger::new(Mode::Buffer);
    let mut runner = BaseContainerRunner::new();
    let mut child = runner
        .spawn(request, &mut logger, StdioMode::Inherit)
        .map_err(|response| {
            format!(
                "the Windows sandbox refused to launch: {}",
                response.error_message
            )
        })?;
    child
        .wait()
        .map_err(|error| format!("the sandboxed command could not be run: {error}"))
}

/// Whether this very process can write `directory`, for `--probe`: a process
/// that can write its working directory but no user directory is confined by an
/// outer sandbox (for example a hosting terminal that sandboxes workspace
/// binaries), which is the usual reason the sandbox cannot initialise.
pub(crate) fn directory_writable(directory: &Path) -> bool {
    let probe = directory.join(format!("write-probe-{}", std::process::id()));
    std::fs::write(&probe, b"probe").is_ok() && std::fs::remove_file(&probe).is_ok()
}

/// AppContainer profile names allow letters, digits, `.`, `-` and `_`.
fn container_name() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!("pigcode-{}-{nanos}", std::process::id())
}

fn unicode_path(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| "the Windows sandbox requires Unicode policy paths".to_string())
}

fn unicode_paths(paths: &[PathBuf]) -> Result<Vec<String>, String> {
    paths.iter().map(|path| unicode_path(path)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_names_are_unique_and_profile_safe() {
        let first = container_name();
        let second = container_name();
        assert_ne!(first, second);
        assert!(
            first
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')),
            "{first}"
        );
        assert!(first.len() < 64);
    }

    #[test]
    fn build_request_carries_exact_argv_and_policy() {
        let plan = LaunchPlan {
            program: "C:\\Program Files\\WindowsPowerShell\\v1.0\\powershell.exe".into(),
            args: vec![
                "-NoLogo".into(),
                "-Command".into(),
                "Get-Content 'a b'".into(),
            ],
            working_directory: std::env::temp_dir(),
            readwrite_paths: vec![std::env::temp_dir()],
            readonly_paths: Vec::new(),
            platform_read_paths: Vec::new(),
            optional_read_paths: Vec::new(),
            denied_paths: Vec::new(),
            metadata_readonly_paths: Vec::new(),
            network_allow: true,
            network_proxy_port: None,
        };
        let request = build_request(&plan, &BTreeMap::new()).expect("request");

        assert!(request.script_code.contains("powershell.exe"));
        assert!(request.script_code.contains("Get-Content"));
        assert_eq!(egress_default(&request), NetworkAction::Allow);
        assert_eq!(request.script_timeout, 0);
        assert!(
            !request.policy.fallback.allow_dacl_mutation,
            "this backend never mutates host ACLs"
        );
        assert!(!request.policy.ui.disable);
        assert!(!request.policy.ui.injection);
    }

    /// The network policy reaches MXC in both directions: an allowed profile
    /// leaves egress and ingress open (host loopback included), a blocked one
    /// denies both.
    #[test]
    fn network_policy_is_carried_to_the_native_request() {
        let plan = LaunchPlan {
            program: "cmd.exe".into(),
            args: vec!["/C".into(), "exit 0".into()],
            working_directory: std::env::temp_dir(),
            readwrite_paths: vec![std::env::temp_dir()],
            readonly_paths: Vec::new(),
            platform_read_paths: Vec::new(),
            optional_read_paths: Vec::new(),
            denied_paths: Vec::new(),
            metadata_readonly_paths: Vec::new(),
            network_allow: false,
            network_proxy_port: None,
        };
        let request = build_request(&plan, &BTreeMap::new()).expect("request");
        assert_eq!(egress_default(&request), NetworkAction::Deny);
        assert_eq!(ingress_default(&request), NetworkAction::Deny);
        assert_eq!(
            host_loopback(&request),
            NetworkAction::Deny,
            "a blocked network must not leave host loopback open"
        );

        let mut proxied = plan.clone();
        proxied.network_proxy_port = Some(43128);
        let request = build_request(&proxied, &BTreeMap::new()).expect("proxied request");
        assert_eq!(egress_default(&request), NetworkAction::Deny);
        assert_eq!(ingress_default(&request), NetworkAction::Deny);
        assert_eq!(host_loopback(&request), NetworkAction::Allow);
        let egress = request.policy.network_egress.as_ref().unwrap();
        assert_eq!(egress.allow.len(), 1);
        assert_eq!(egress.allow[0].to[0].cidr.address, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(egress.allow[0].to[0].cidr.prefix_length, 32);
        assert_eq!(egress.allow[0].ports[0].protocol, NetworkProtocol::Tcp);
        assert_eq!(egress.allow[0].ports[0].port, Some(43128));

        let mut allowed = plan;
        allowed.network_allow = true;
        let request = build_request(&allowed, &BTreeMap::new()).expect("request");
        assert_eq!(egress_default(&request), NetworkAction::Allow);
        assert_eq!(ingress_default(&request), NetworkAction::Allow);
        assert_eq!(host_loopback(&request), NetworkAction::Allow);
    }

    fn egress_default(request: &ExecutionRequest) -> NetworkAction {
        request
            .policy
            .network_egress
            .as_ref()
            .expect("egress policy is always set")
            .default
    }

    fn ingress_default(request: &ExecutionRequest) -> NetworkAction {
        request
            .policy
            .network_ingress
            .as_ref()
            .expect("ingress policy is always set")
            .default
    }

    fn host_loopback(request: &ExecutionRequest) -> NetworkAction {
        request
            .policy
            .network_ingress
            .as_ref()
            .expect("ingress policy is always set")
            .host_loopback
    }

    /// The read-only profile reaches the native policy as an empty writable
    /// list, and every other list (read-only, deny) is still populated.
    #[test]
    fn read_only_profile_sends_no_writable_paths() {
        let plan = LaunchPlan {
            program: "cmd.exe".into(),
            args: vec!["/C".into(), "exit 0".into()],
            working_directory: std::env::temp_dir(),
            readwrite_paths: Vec::new(),
            readonly_paths: vec![std::env::temp_dir()],
            platform_read_paths: Vec::new(),
            optional_read_paths: Vec::new(),
            denied_paths: vec![std::env::temp_dir().join("secret")],
            metadata_readonly_paths: Vec::new(),
            network_allow: true,
            network_proxy_port: None,
        };
        let request = build_request(&plan, &BTreeMap::new()).expect("request");
        assert!(request.policy.readwrite_paths.is_empty());
        assert!(!request.policy.readonly_paths.is_empty());
        assert!(!request.policy.denied_paths.is_empty());
    }

    #[test]
    fn silences_git_xdg_probes_when_user_config_is_denied() {
        let Some(profile) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
        else {
            return;
        };
        let dot_config = PathBuf::from(profile).join(".config");
        let plan = LaunchPlan {
            program: "cmd.exe".into(),
            args: vec!["/C".into(), "exit 0".into()],
            working_directory: std::env::temp_dir(),
            readwrite_paths: Vec::new(),
            readonly_paths: Vec::new(),
            platform_read_paths: Vec::new(),
            optional_read_paths: Vec::new(),
            denied_paths: vec![dot_config],
            metadata_readonly_paths: Vec::new(),
            network_allow: false,
            network_proxy_port: None,
        };
        let mut base = BTreeMap::new();
        base.insert("GIT_CONFIG_COUNT".to_string(), "1".to_string());
        base.insert("GIT_CONFIG_KEY_0".to_string(), "user.name".to_string());
        base.insert("GIT_CONFIG_VALUE_0".to_string(), "Tester".to_string());

        let env = apply_sandbox_git_env(&plan, &base);
        assert_eq!(env.get("GIT_CONFIG_COUNT").map(String::as_str), Some("3"));
        assert_eq!(env.get("GIT_CONFIG_KEY_0").map(String::as_str), Some("user.name"));
        assert_eq!(env.get("GIT_CONFIG_KEY_1").map(String::as_str), Some("core.excludesFile"));
        assert_eq!(env.get("GIT_CONFIG_VALUE_1").map(String::as_str), Some(""));
        assert_eq!(env.get("GIT_CONFIG_KEY_2").map(String::as_str), Some("core.attributesFile"));
        assert_eq!(env.get("GIT_CONFIG_VALUE_2").map(String::as_str), Some(""));

        // When `~/.config` is NOT denied, env is untouched.
        let open_plan = LaunchPlan {
            denied_paths: Vec::new(),
            ..plan
        };
        assert_eq!(apply_sandbox_git_env(&open_plan, &base), base);
    }
}
