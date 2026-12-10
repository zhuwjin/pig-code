use std::path::{Path, PathBuf};

use pig_protocol::AppConfig;

/// Default environment identifier for host-local workspaces.
pub const LOCAL_ENV_ID: &str = "local";

/// One workspace's trust decision, decided once from the merged system + user
/// configuration and then carried by every project-file loader.
///
/// Trust is deliberately a value, not a bool passed around: it binds both the
/// execution environment identifier (`env_id`) and the canonical workspace root
/// to the decision, so a trust token minted for one workspace or environment
/// (`local`) cannot be reused to admit another workspace's or remote
/// environment's `.pigcode` files (`docker:...`, `ssh:...`, `exec-server:...`).
/// The decision source is `[security] trusted_projects` — the same list that
/// admits project hooks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceTrust {
    env_id: String,
    root: PathBuf,
    trusted: bool,
}

impl WorkspaceTrust {
    /// Mint a decision for a local `workspace`; the root is canonicalized once.
    pub fn new(workspace: &Path, trusted: bool) -> Self {
        Self {
            env_id: LOCAL_ENV_ID.to_string(),
            root: canonical_workspace(workspace),
            trusted,
        }
    }

    /// Mint a decision scoped to a specific execution environment (`env_id`).
    /// For non-local environments, the path is kept in target-environment form
    /// rather than canonicalized against the local host filesystem.
    pub fn for_env(env_id: impl Into<String>, workspace: &Path, trusted: bool) -> Self {
        let env_id = env_id.into();
        let root = if env_id == LOCAL_ENV_ID {
            canonical_workspace(workspace)
        } else {
            workspace.to_path_buf()
        };
        Self {
            env_id,
            root,
            trusted,
        }
    }

    /// Decide from a typed config snapshot (`[security] trusted_projects`) for a local workspace.
    /// A missing snapshot is untrusted.
    pub fn for_config(config: Option<&AppConfig>, workspace: &Path) -> Self {
        let trusted = config.is_some_and(|config| config_trusts_workspace(config, workspace));
        Self::new(workspace, trusted)
    }

    /// Decide from a typed config snapshot for a specific execution environment.
    /// Remote environments require an explicit `{env_id}:{workspace}` entry in
    /// `[security] trusted_projects` and NEVER inherit local-path trust.
    pub fn for_config_in_env(
        config: Option<&AppConfig>,
        env_id: &str,
        workspace: &Path,
    ) -> Self {
        let trusted = config
            .is_some_and(|config| config_trusts_workspace_in_env(config, env_id, workspace));
        Self::for_env(env_id, workspace, trusted)
    }

    pub fn untrusted(workspace: &Path) -> Self {
        Self::new(workspace, false)
    }

    pub fn untrusted_in_env(env_id: impl Into<String>, workspace: &Path) -> Self {
        Self::for_env(env_id, workspace, false)
    }

    /// Environment identifier this trust decision belongs to (`"local"`, `"docker:..."`, etc.).
    pub fn env_id(&self) -> &str {
        &self.env_id
    }

    /// Canonical workspace root this decision belongs to.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// Whether this decision admits project files of a local `workspace`: it
    /// must be trusted, scoped to `"local"`, **and** name the same canonical root.
    pub fn admits(&self, workspace: &Path) -> bool {
        self.admits_in_env(LOCAL_ENV_ID, workspace)
    }

    /// Whether this decision admits project files of `(env_id, workspace)`.
    pub fn admits_in_env(&self, env_id: &str, workspace: &Path) -> bool {
        if !self.trusted || self.env_id != env_id {
            return false;
        }
        if env_id == LOCAL_ENV_ID {
            canonical_workspace(workspace) == self.root
        } else {
            workspace == self.root
        }
    }
}

pub(crate) fn canonical_workspace(workspace: &Path) -> PathBuf {
    workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf())
}

/// Compare two local workspace paths canonically (handling symlinks, `/var` vs
/// `/private/var`, Windows `\\?\` verbatim prefixes, separator styles, and case).
pub fn same_local_workspace(a: &Path, b: &Path) -> bool {
    let ca = canonical_workspace(a);
    let cb = canonical_workspace(b);
    if ca == cb {
        return true;
    }
    let na = pig_utils::paths::normalize_workspace_path(&ca);
    let nb = pig_utils::paths::normalize_workspace_path(&cb);
    #[cfg(windows)]
    {
        na.to_string_lossy()
            .eq_ignore_ascii_case(&nb.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        na == nb
    }
}

/// Whether a typed config trusts `workspace`: the `[security] trusted_projects`
/// list, compared canonically. One trust per workspace admits the project's
/// hooks, MCP servers, agent profiles, skills, permission rules and
/// `.pigcode/config.toml` layer, as in Codex.
pub fn config_trusts_workspace(config: &AppConfig, workspace: &Path) -> bool {
    config
        .security
        .trusted_projects
        .iter()
        .any(|entry| same_local_workspace(Path::new(entry), workspace))
}

/// Environment-scoped trust lookup. For `"local"`, matches canonical paths;
/// for remote environments, requires an explicit `"{env_id}:{workspace}"` entry.
pub fn config_trusts_workspace_in_env(
    config: &AppConfig,
    env_id: &str,
    workspace: &Path,
) -> bool {
    if env_id == LOCAL_ENV_ID {
        return config_trusts_workspace(config, workspace);
    }
    let expected = format!("{env_id}:{}", workspace.display());
    config
        .security
        .trusted_projects
        .iter()
        .any(|entry| entry == &expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_hook_trust_entries_are_not_read() {
        let path = std::env::temp_dir().join("legacy-hook-trust");
        let config: AppConfig = toml::from_str(&format!(
            "providers = []\ndefault_provider = \"\"\ndefault_model = \"\"\n[hooks]\ntrusted_projects = [{:?}]\n",
            path.display().to_string()
        ))
        .expect("legacy hook config parses");
        assert!(config.security.trusted_projects.is_empty());
        assert!(!WorkspaceTrust::for_config(Some(&config), &path).admits(&path));
    }

    #[test]
    fn local_trust_never_admits_remote_environment_for_same_path() {
        let path = Path::new("/srv/demo");
        let mut config = AppConfig::default();
        config
            .security
            .trusted_projects
            .push(canonical_workspace(path).display().to_string());

        let local_trust = WorkspaceTrust::for_config(Some(&config), path);
        assert!(local_trust.admits(path));
        assert!(!local_trust.admits_in_env("docker:dev", path));
        assert!(!local_trust.admits_in_env("ssh:prod", path));
        assert!(!local_trust.admits_in_env("exec-server:ci", path));

        let remote_trust = WorkspaceTrust::for_config_in_env(Some(&config), "docker:dev", path);
        assert!(!remote_trust.is_trusted());
        assert!(!remote_trust.admits_in_env("docker:dev", path));

        config
            .security
            .trusted_projects
            .push(format!("docker:dev:{}", path.display()));
        let explicit_remote = WorkspaceTrust::for_config_in_env(Some(&config), "docker:dev", path);
        assert!(explicit_remote.admits_in_env("docker:dev", path));
        assert!(!explicit_remote.admits_in_env("ssh:prod", path));
        assert!(!explicit_remote.admits(path));
    }
}
