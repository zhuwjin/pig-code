//! Built-in language server presets, binary auto-detection (including VS Code
//! Roslyn discovery for C#/.NET), project root resolution, and C# `.csproj` ->
//! `.sln`/`.slnx` attribution.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use pig_protocol::{LspConfig, LspServerConfig, LspServerStatus};

/// Adapter kind controlling language-specific startup & post-initialize hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LspAdapter {
    Standard,
    /// Official Microsoft Roslyn Language Server (`Microsoft.CodeAnalysis.LanguageServer`):
    /// requires explicit `solution/open` or `project/open` notification after `initialized`.
    Roslyn,
    /// `csharp-ls`: accepts explicit `-s <solution.sln>` to avoid multi-solution ambiguity.
    CSharpLs,
    /// `omnisharp -lsp`: accepts `-s <solution_or_project_dir>`, handles legacy .NET Framework.
    OmniSharp,
}

impl LspAdapter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Roslyn => "roslyn",
            Self::CSharpLs => "csharp-ls",
            Self::OmniSharp => "omnisharp",
        }
    }
}

#[derive(Clone, Debug)]
pub struct BuiltinCandidate {
    pub command: &'static str,
    pub args: &'static [&'static str],
    pub adapter: LspAdapter,
}

#[derive(Clone, Debug)]
pub struct BuiltinPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub language_id: &'static str,
    pub extensions: &'static [&'static str],
    pub root_markers: &'static [&'static str],
    pub candidates: &'static [BuiltinCandidate],
}

pub const BUILTIN_PRESETS: &[BuiltinPreset] = &[
    BuiltinPreset {
        id: "rust",
        label: "Rust",
        language_id: "rust",
        extensions: &["rs"],
        root_markers: &["Cargo.toml"],
        candidates: &[BuiltinCandidate {
            command: "rust-analyzer",
            args: &[],
            adapter: LspAdapter::Standard,
        }],
    },
    BuiltinPreset {
        id: "typescript",
        label: "TypeScript / JavaScript",
        language_id: "typescript",
        extensions: &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"],
        root_markers: &["tsconfig.json", "jsconfig.json", "package.json"],
        candidates: &[
            BuiltinCandidate {
                command: "vtsls",
                args: &["--stdio"],
                adapter: LspAdapter::Standard,
            },
            BuiltinCandidate {
                command: "typescript-language-server",
                args: &["--stdio"],
                adapter: LspAdapter::Standard,
            },
        ],
    },
    BuiltinPreset {
        id: "csharp",
        label: "C# / .NET",
        language_id: "csharp",
        extensions: &["cs"],
        root_markers: &["*.sln", "*.slnx", "*.csproj"],
        candidates: &[
            BuiltinCandidate {
                command: "roslyn-language-server",
                args: &["--stdio", "--logLevel", "Warning"],
                adapter: LspAdapter::Roslyn,
            },
            BuiltinCandidate {
                command: "Microsoft.CodeAnalysis.LanguageServer",
                args: &["--stdio", "--logLevel", "Warning"],
                adapter: LspAdapter::Roslyn,
            },
            BuiltinCandidate {
                command: "csharp-ls",
                args: &[],
                adapter: LspAdapter::CSharpLs,
            },
            BuiltinCandidate {
                command: "omnisharp",
                args: &["-lsp"],
                adapter: LspAdapter::OmniSharp,
            },
        ],
    },
    BuiltinPreset {
        id: "python",
        label: "Python",
        language_id: "python",
        extensions: &["py", "pyi"],
        root_markers: &["pyproject.toml", "pyrightconfig.json", "setup.py"],
        candidates: &[
            BuiltinCandidate {
                command: "basedpyright-langserver",
                args: &["--stdio"],
                adapter: LspAdapter::Standard,
            },
            BuiltinCandidate {
                command: "pyright-langserver",
                args: &["--stdio"],
                adapter: LspAdapter::Standard,
            },
            BuiltinCandidate {
                command: "pylsp",
                args: &[],
                adapter: LspAdapter::Standard,
            },
        ],
    },
    BuiltinPreset {
        id: "go",
        label: "Go",
        language_id: "go",
        extensions: &["go"],
        root_markers: &["go.work", "go.mod"],
        candidates: &[BuiltinCandidate {
            command: "gopls",
            args: &[],
            adapter: LspAdapter::Standard,
        }],
    },
    BuiltinPreset {
        id: "cpp",
        label: "C / C++",
        language_id: "cpp",
        extensions: &["c", "h", "cpp", "hpp", "cc", "cxx", "hh", "hxx"],
        root_markers: &["compile_commands.json", "CMakeLists.txt", ".clangd"],
        candidates: &[BuiltinCandidate {
            command: "clangd",
            args: &[],
            adapter: LspAdapter::Standard,
        }],
    },
];

/// Fully resolved launch specification for a single LSP server instance.
#[derive(Clone, Debug)]
pub struct ResolvedServerSpec {
    pub id: String,
    pub language_id: String,
    pub command: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub adapter: LspAdapter,
    pub root_dir: PathBuf,
    pub initialization_options: Option<serde_json::Value>,
    /// C#-specific resolved solution/project metadata.
    pub csharp_target: Option<CSharpTarget>,
}

/// Resolved C#/.NET project and solution attribution for a `.cs` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CSharpTarget {
    pub solution: Option<PathBuf>,
    pub project: Option<PathBuf>,
    /// Effective MSBuild `Configuration` (e.g. `Debug`, `Release`) when configured or auto-detected.
    pub configuration: Option<String>,
    /// Effective MSBuild `Platform` (e.g. `x64`, `x86`) when configured or auto-detected.
    pub platform: Option<String>,
    /// True when `configuration`/`platform` were inferred automatically from `.csproj`/`.sln`.
    pub auto_detected_build_props: bool,
    /// True when a `.csproj` exists without `obj/project.assets.json` (needs `dotnet restore`).
    pub missing_restore_assets: bool,
    /// True when multiple solutions referenced the same `.csproj` and a deterministic pick was made.
    pub ambiguous_solutions: Vec<PathBuf>,
}

/// Map a file extension to an LSP `languageId`.
pub fn language_id_for_extension(ext: &str, fallback: &str) -> String {
    match ext.to_ascii_lowercase().as_str() {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "cs" => "csharp",
        "py" | "pyi" => "python",
        "go" => "go",
        "c" | "h" => "c",
        "cpp" | "hpp" | "cc" | "cxx" | "hh" | "hxx" => "cpp",
        "java" => "java",
        "vue" => "vue",
        "kt" | "kts" => "kotlin",
        "lua" => "lua",
        _ => fallback,
    }
    .to_string()
}

/// Load optional workspace-level `.pigcode/lsp.json` overrides (trusted workspaces only)
/// and merge them over the user-level `LspConfig`.
pub fn effective_config(base: &LspConfig, workspace_root: &Path, trusted: bool) -> LspConfig {
    let mut merged = base.clone();
    if !trusted {
        return merged;
    }
    let project_file = workspace_root.join(".pigcode").join("lsp.json");
    let Ok(raw) = std::fs::read_to_string(&project_file) else {
        return merged;
    };
    let Ok(project_cfg) = serde_json::from_str::<LspConfig>(&raw) else {
        tracing::warn!(path = %project_file.display(), "ignoring invalid .pigcode/lsp.json");
        return merged;
    };
    if !project_cfg.enabled {
        merged.enabled = false;
    }
    for (id, server) in project_cfg.servers {
        merged.servers.insert(id, server);
    }
    merged
}

/// Probe availability of every built-in preset and custom configured server.
pub fn probe_server_statuses(config: &LspConfig) -> Vec<LspServerStatus> {
    let mut statuses = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    for preset in BUILTIN_PRESETS {
        seen.insert(preset.id.to_string());
        let override_cfg = config.servers.get(preset.id);
        let enabled = config.enabled && override_cfg.is_none_or(|c| c.enabled);
        let extensions: Vec<String> = override_cfg
            .filter(|c| !c.extensions.is_empty())
            .map(|c| normalize_extensions(&c.extensions))
            .unwrap_or_else(|| preset.extensions.iter().map(|s| s.to_string()).collect());
        let (resolved, adapter) = resolve_preset_binary(preset, override_cfg);
        let candidates: Vec<String> = override_cfg
            .and_then(|c| c.command.as_deref())
            .map(|c| vec![c.to_string()])
            .unwrap_or_else(|| {
                preset
                    .candidates
                    .iter()
                    .map(|c| c.command.to_string())
                    .collect()
            });
        statuses.push(LspServerStatus {
            id: preset.id.to_string(),
            label: preset.label.to_string(),
            extensions,
            enabled,
            available: resolved.is_some(),
            resolved_command: resolved.map(|p| p.display().to_string()),
            candidates,
            adapter: adapter.as_str().to_string(),
            builtin: true,
        });
    }

    for (id, server) in &config.servers {
        if seen.contains(id) {
            continue;
        }
        let resolved = server
            .command
            .as_deref()
            .and_then(resolve_executable);
        let adapter = infer_adapter(id, server.command.as_deref().unwrap_or(""));
        statuses.push(LspServerStatus {
            id: id.clone(),
            label: id.clone(),
            extensions: normalize_extensions(&server.extensions),
            enabled: config.enabled && server.enabled,
            available: resolved.is_some(),
            resolved_command: resolved.map(|p| p.display().to_string()),
            candidates: server.command.clone().into_iter().collect(),
            adapter: adapter.as_str().to_string(),
            builtin: false,
        });
    }

    statuses
}

/// Resolve the server specification that should handle `file_path` inside `workspace_root`.
pub fn resolve_server_for_file(
    config: &LspConfig,
    workspace_root: &Path,
    file_path: &Path,
) -> Result<ResolvedServerSpec, String> {
    if !config.enabled {
        return Err("LSP is disabled in settings ([lsp] enabled = false).".to_string());
    }
    let ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .ok_or_else(|| format!("File `{}` has no extension; cannot select an LSP server.", file_path.display()))?;

    // 1. Check custom (non-builtin) server entries first so explicit custom
    // overrides take precedence.
    for (id, server) in &config.servers {
        if BUILTIN_PRESETS.iter().any(|p| p.id == id) {
            continue;
        }
        let exts = normalize_extensions(&server.extensions);
        if !exts.iter().any(|e| e == &ext) {
            continue;
        }
        if !server.enabled {
            return Err(format!("LSP server `{id}` is disabled in config."));
        }
        let cmd_raw = server
            .command
            .as_deref()
            .ok_or_else(|| format!("Custom LSP server `{id}` is missing `command`."))?;
        let command = resolve_executable(cmd_raw).ok_or_else(|| {
            format!("Custom LSP server `{id}` command `{cmd_raw}` was not found on PATH.")
        })?;
        let adapter = infer_adapter(id, cmd_raw);
        let root_dir = detect_project_root(file_path, workspace_root, &server.root_markers);
        return Ok(ResolvedServerSpec {
            id: id.clone(),
            language_id: language_id_for_extension(&ext, id),
            command,
            args: server.args.clone(),
            env: server.env.clone(),
            adapter,
            root_dir,
            initialization_options: server.initialization_options.clone(),
            csharp_target: None,
        });
    }

    // 2. Check built-in presets (respecting per-id overrides from `config.servers`).
    for preset in BUILTIN_PRESETS {
        let override_cfg = config.servers.get(preset.id);
        let exts: Vec<String> = override_cfg
            .filter(|c| !c.extensions.is_empty())
            .map(|c| normalize_extensions(&c.extensions))
            .unwrap_or_else(|| preset.extensions.iter().map(|s| s.to_string()).collect());
        if !exts.iter().any(|e| e == &ext) {
            continue;
        }
        if override_cfg.is_some_and(|c| !c.enabled) {
            return Err(format!("Built-in LSP `{}` is disabled in config.", preset.id));
        }

        let (command, base_args, adapter) = resolve_preset_launch(preset, override_cfg)
            .ok_or_else(|| {
                let names: Vec<&str> = preset.candidates.iter().map(|c| c.command).collect();
                format!(
                    "No {} language server found on PATH (looked for: {}). Install one or configure `[lsp.servers.{}]`.",
                    preset.label,
                    names.join(", "),
                    preset.id
                )
            })?;

        let markers: Vec<String> = override_cfg
            .filter(|c| !c.root_markers.is_empty())
            .map(|c| c.root_markers.clone())
            .unwrap_or_else(|| preset.root_markers.iter().map(|s| s.to_string()).collect());

        let mut args = base_args;
        let mut env = override_cfg.map(|c| c.env.clone()).unwrap_or_default();
        let mut root_dir = detect_project_root(file_path, workspace_root, &markers);
        let mut csharp_target = None;

        if preset.id == "csharp" {
            let target = resolve_csharp_target(
                file_path,
                workspace_root,
                override_cfg.and_then(|c| c.solution.as_deref()),
                override_cfg.and_then(|c| c.configuration.as_deref()),
                override_cfg.and_then(|c| c.platform.as_deref()),
            )?;
            if let Some(sln) = &target.solution {
                if let Some(parent) = sln.parent() {
                    root_dir = parent.to_path_buf();
                }
            } else if let Some(proj) = &target.project
                && let Some(parent) = proj.parent()
            {
                root_dir = parent.to_path_buf();
            }
            if let Some(cfg_val) = &target.configuration {
                env.entry("Configuration".to_string())
                    .or_insert_with(|| cfg_val.clone());
            }
            if let Some(plat_val) = &target.platform {
                env.entry("Platform".to_string())
                    .or_insert_with(|| plat_val.clone());
            }
            match adapter {
                LspAdapter::Roslyn => {
                    if !args.iter().any(|a| a.eq_ignore_ascii_case("--stdio")) {
                        args.push("--stdio".to_string());
                    }
                    if !args.iter().any(|a| {
                        let low = a.to_ascii_lowercase();
                        low == "--loglevel" || low.starts_with("--loglevel=")
                    }) {
                        args.push("--logLevel".to_string());
                        args.push("Warning".to_string());
                    }
                    if !args.iter().any(|a| {
                        let low = a.to_ascii_lowercase();
                        low == "--extensionlogdirectory"
                            || low.starts_with("--extensionlogdirectory=")
                    }) {
                        let log_dir = std::env::temp_dir().join("pig-code-roslyn-logs");
                        let _ = std::fs::create_dir_all(&log_dir);
                        args.push("--extensionLogDirectory".to_string());
                        args.push(log_dir.display().to_string());
                    }
                }
                LspAdapter::CSharpLs => {
                    if let Some(sln) = &target.solution
                        && !args.iter().any(|a| a == "-s" || a == "--solution")
                    {
                        args.push("-s".to_string());
                        args.push(sln.display().to_string());
                    }
                }
                LspAdapter::OmniSharp => {
                    if !args.iter().any(|a| a == "-s" || a == "--source") {
                        let source = target
                            .solution
                            .as_deref()
                            .unwrap_or(root_dir.as_path());
                        args.push("-s".to_string());
                        args.push(source.display().to_string());
                    }
                    if let Some(cfg_val) = &target.configuration
                        && !args
                            .iter()
                            .any(|a| a.to_ascii_lowercase().starts_with("msbuild:configuration="))
                    {
                        args.push(format!("MsBuild:Configuration={cfg_val}"));
                    }
                    if let Some(plat_val) = &target.platform
                        && !args
                            .iter()
                            .any(|a| a.to_ascii_lowercase().starts_with("msbuild:platform="))
                    {
                        args.push(format!("MsBuild:Platform={plat_val}"));
                    }
                }
                LspAdapter::Standard => {}
            }
            csharp_target = Some(target);
        }

        return Ok(ResolvedServerSpec {
            id: preset.id.to_string(),
            language_id: language_id_for_extension(&ext, preset.language_id),
            command,
            args,
            env,
            adapter,
            root_dir,
            initialization_options: override_cfg.and_then(|c| c.initialization_options.clone()),
            csharp_target,
        });
    }

    Err(format!(
        "No LSP server is configured for `.{ext}` files. Use Read/Grep or configure `[lsp.servers.<name>]`."
    ))
}

fn normalize_extensions(raw: &[String]) -> Vec<String> {
    raw.iter()
        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn infer_adapter(id: &str, command: &str) -> LspAdapter {
    let lower = command.to_ascii_lowercase();
    if lower.contains("microsoft.codeanalysis.languageserver")
        || lower.contains("roslyn-language-server")
        || lower.contains("roslyn")
    {
        LspAdapter::Roslyn
    } else if lower.contains("csharp-ls") {
        LspAdapter::CSharpLs
    } else if lower.contains("omnisharp") {
        LspAdapter::OmniSharp
    } else if id == "csharp" {
        LspAdapter::CSharpLs
    } else {
        LspAdapter::Standard
    }
}

fn resolve_preset_binary(
    preset: &BuiltinPreset,
    override_cfg: Option<&LspServerConfig>,
) -> (Option<PathBuf>, LspAdapter) {
    match resolve_preset_launch(preset, override_cfg) {
        Some((path, _, adapter)) => (Some(path), adapter),
        None => (
            None,
            preset
                .candidates
                .first()
                .map(|c| c.adapter)
                .unwrap_or(LspAdapter::Standard),
        ),
    }
}

fn resolve_preset_launch(
    preset: &BuiltinPreset,
    override_cfg: Option<&LspServerConfig>,
) -> Option<(PathBuf, Vec<String>, LspAdapter)> {
    if let Some(cfg) = override_cfg
        && let Some(cmd) = cfg.command.as_deref()
    {
        let resolved = resolve_executable(cmd)?;
        let adapter = infer_adapter(preset.id, cmd);
        return Some((resolved, cfg.args.clone(), adapter));
    }
    for candidate in preset.candidates {
        if let Some(path) = resolve_executable(candidate.command) {
            let args = override_cfg
                .filter(|c| !c.args.is_empty())
                .map(|c| c.args.clone())
                .unwrap_or_else(|| candidate.args.iter().map(|s| s.to_string()).collect());
            return Some((path, args, candidate.adapter));
        }
        // Special auto-discovery for Roslyn shipped inside VS Code / Cursor C# extensions
        // (checked on the Microsoft.CodeAnalysis.LanguageServer slot so an explicit
        // `roslyn-language-server` dotnet global tool on PATH takes priority).
        if candidate.command == "Microsoft.CodeAnalysis.LanguageServer"
            && let Some(roslyn_path) = discover_vscode_roslyn_binary()
        {
            let args = override_cfg
                .filter(|c| !c.args.is_empty())
                .map(|c| c.args.clone())
                .unwrap_or_else(|| candidate.args.iter().map(|s| s.to_string()).collect());
            return Some((roslyn_path, args, LspAdapter::Roslyn));
        }
    }
    None
}

/// Resolve an executable by absolute/relative path or `PATH` lookup (handling
/// Windows `.exe`/`.cmd`/`.bat` extensions automatically).
pub fn resolve_executable(command: &str) -> Option<PathBuf> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let direct = PathBuf::from(trimmed);
    if direct.components().count() > 1 || direct.is_absolute() {
        return direct.is_file().then_some(direct);
    }
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let exts: Vec<String> = {
        let mut out = vec!["".to_string()];
        if let Some(pathext) = std::env::var_os("PATHEXT") {
            for ext in pathext.to_string_lossy().split(';') {
                let ext = ext.trim();
                if !ext.is_empty() {
                    out.push(ext.to_ascii_lowercase());
                }
            }
        } else {
            out.extend([".exe".into(), ".cmd".into(), ".bat".into()]);
        }
        out
    };
    #[cfg(not(windows))]
    let exts: Vec<String> = vec![String::new()];

    for dir in std::env::split_paths(&path_var) {
        for ext in &exts {
            let candidate = if ext.is_empty() || trimmed.to_ascii_lowercase().ends_with(ext) {
                dir.join(trimmed)
            } else {
                dir.join(format!("{trimmed}{ext}"))
            };
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Discover `Microsoft.CodeAnalysis.LanguageServer` bundled inside an installed
/// VS Code / Cursor `ms-dotnettools.csharp-*` extension directory so .NET users
/// do not need a separate global install.
fn discover_vscode_roslyn_binary() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)?;
    let binary_name = if cfg!(windows) {
        "Microsoft.CodeAnalysis.LanguageServer.exe"
    } else {
        "Microsoft.CodeAnalysis.LanguageServer"
    };
    let extension_roots = [
        home.join(".vscode").join("extensions"),
        home.join(".vscode-insiders").join("extensions"),
        home.join(".cursor").join("extensions"),
    ];
    let mut matches: Vec<PathBuf> = Vec::new();
    for root in extension_roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !name.starts_with("ms-dotnettools.csharp-") {
                continue;
            }
            let roslyn_dir = entry.path().join(".roslyn");
            let direct = roslyn_dir.join(binary_name);
            if direct.is_file() {
                matches.push(direct);
            } else if let Ok(subdirs) = std::fs::read_dir(&roslyn_dir) {
                for sub in subdirs.flatten() {
                    let nested = sub.path().join(binary_name);
                    if nested.is_file() {
                        matches.push(nested);
                    }
                }
            }
        }
    }
    // Sort lexicographically descending so the newest extension version wins.
    matches.sort();
    matches.pop()
}

/// Walk up from `file_path`'s directory to `workspace_root` (inclusive) to find
/// the closest directory containing any of `markers` (supports literal filenames
/// and simple `*.ext` suffix globs). Falls back to `workspace_root`.
pub fn detect_project_root(
    file_path: &Path,
    workspace_root: &Path,
    markers: &[String],
) -> PathBuf {
    let ws = canonical_or_owned(workspace_root);
    let start_dir = file_path
        .parent()
        .map(canonical_or_owned)
        .unwrap_or_else(|| ws.clone());

    if markers.is_empty() {
        return ws;
    }
    let mut cursor = start_dir.as_path();
    loop {
        if dir_has_any_marker(cursor, markers) {
            return cursor.to_path_buf();
        }
        if cursor == ws || !cursor.starts_with(&ws) {
            break;
        }
        let Some(parent) = cursor.parent() else {
            break;
        };
        cursor = parent;
    }
    ws
}

fn dir_has_any_marker(dir: &Path, markers: &[String]) -> bool {
    for marker in markers {
        if let Some(suffix) = marker.strip_prefix('*') {
            let suffix_lower = suffix.to_ascii_lowercase();
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if name.ends_with(&suffix_lower) && entry.path().is_file() {
                        return true;
                    }
                }
            }
        } else if dir.join(marker).exists() {
            return true;
        }
    }
    false
}

/// Resolve the exact `.csproj` and owning `.sln`/`.slnx` for a C# source file
/// inside `workspace_root`, avoiding multi-solution ambiguity errors in
/// `csharp-ls`, Roslyn, and OmniSharp.
pub fn resolve_csharp_target(
    file_path: &Path,
    workspace_root: &Path,
    explicit_solution: Option<&str>,
    explicit_configuration: Option<&str>,
    explicit_platform: Option<&str>,
) -> Result<CSharpTarget, String> {
    let ws = canonical_or_owned(workspace_root);
    let file_can = canonical_or_owned(file_path);

    // 1. Find nearest `.csproj` walking up from the `.cs` file.
    let project = find_nearest_file_with_ext(&file_can, &ws, &["csproj"]);
    let missing_restore_assets = project
        .as_ref()
        .and_then(|p| p.parent())
        .is_some_and(|dir| !dir.join("obj").join("project.assets.json").is_file());

    // 2. Explicit solution override wins immediately.
    if let Some(raw) = explicit_solution.map(str::trim).filter(|s| !s.is_empty()) {
        let candidate = {
            let p = PathBuf::from(raw);
            if p.is_absolute() { p } else { ws.join(p) }
        };
        if !candidate.is_file() {
            return Err(format!(
                "Configured C# solution `{}` does not exist.",
                candidate.display()
            ));
        }
        let solution = Some(canonical_or_owned(&candidate));
        let (configuration, platform, auto_detected_build_props) = detect_csharp_build_props(
            project.as_deref(),
            solution.as_deref(),
            explicit_configuration,
            explicit_platform,
        );
        return Ok(CSharpTarget {
            solution,
            project,
            configuration,
            platform,
            auto_detected_build_props,
            missing_restore_assets,
            ambiguous_solutions: Vec::new(),
        });
    }

    // 3. Collect candidate `.sln` / `.slnx` files along ancestor directories from
    // the project directory (or file directory) up to workspace_root, plus one
    // level of immediate workspace directories if none are on the ancestor chain.
    let start_dir = project
        .as_deref()
        .and_then(Path::parent)
        .or_else(|| file_can.parent())
        .unwrap_or(&ws);
    let mut sln_candidates = collect_ancestor_solutions(start_dir, &ws);
    if sln_candidates.is_empty() {
        sln_candidates = collect_immediate_solutions(&ws);
    }

    // 4. Filter solutions that explicitly reference `nearest_csproj`.
    let mut matching: Vec<PathBuf> = if let Some(proj) = &project {
        sln_candidates
            .iter()
            .filter(|sln| solution_references_project(sln, proj))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };

    if matching.is_empty() && sln_candidates.len() == 1 {
        matching.push(sln_candidates[0].clone());
    }

    let (chosen, ambiguous) = if matching.len() <= 1 {
        (matching.into_iter().next(), Vec::new())
    } else {
        // Deterministic tie-break: deepest path (closest to `.csproj`), then
        // matching parent directory name, then lexical order.
        let mut ranked = matching.clone();
        ranked.sort_by(|a, b| {
            let depth_a = a.components().count();
            let depth_b = b.components().count();
            let stem_match = |p: &Path| {
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let dir = p
                    .parent()
                    .and_then(|d| d.file_name())
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                stem.eq_ignore_ascii_case(dir)
            };
            depth_b
                .cmp(&depth_a)
                .then_with(|| stem_match(b).cmp(&stem_match(a)))
                .then_with(|| a.cmp(b))
        });
        let best = ranked[0].clone();
        (Some(best), ranked)
    };

    let (configuration, platform, auto_detected_build_props) = detect_csharp_build_props(
        project.as_deref(),
        chosen.as_deref(),
        explicit_configuration,
        explicit_platform,
    );

    Ok(CSharpTarget {
        solution: chosen,
        project,
        configuration,
        platform,
        auto_detected_build_props,
        missing_restore_assets,
        ambiguous_solutions: ambiguous,
    })
}

/// Resolve effective MSBuild `Configuration` / `Platform` for a C# project.
///
/// Explicit overrides always win. When `platform` is not configured, conservatively
/// inspects `.csproj` (first reference-bearing conditional `<ItemGroup>` blocks,
/// then `<Platforms>` / `<PlatformTarget>` / project-wide conditions) and falls back
/// to `.sln` `SolutionConfigurationPlatforms` so projects that gate `<Reference>`
/// entries on `Debug|x64` (instead of `AnyCPU`) load cleanly without manual setup.
pub fn detect_csharp_build_props(
    project: Option<&Path>,
    solution: Option<&Path>,
    explicit_configuration: Option<&str>,
    explicit_platform: Option<&str>,
) -> (Option<String>, Option<String>, bool) {
    let mut cfg = explicit_configuration
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut plat = explicit_platform
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if plat.is_some() {
        return (cfg, plat, false);
    }

    let mut inferred: Option<(Option<String>, String)> = None;

    if let Some(proj_path) = project
        && let Ok(xml) = std::fs::read_to_string(proj_path)
    {
        inferred = infer_build_props_from_csproj(&xml);
    }

    if inferred.is_none()
        && let Some(sln_path) = solution
        && sln_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("sln"))
        && let Ok(sln_text) = std::fs::read_to_string(sln_path)
    {
        inferred = infer_build_props_from_sln(&sln_text);
    }

    if let Some((inferred_cfg, inferred_plat)) = inferred {
        plat = Some(inferred_plat);
        if cfg.is_none() {
            cfg = Some(inferred_cfg.unwrap_or_else(|| "Debug".to_string()));
        }
        return (cfg, plat, true);
    }

    (cfg, plat, false)
}

fn is_any_cpu(raw: &str) -> bool {
    let compact: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    compact == "anycpu"
}

fn platform_rank(plat: &str) -> u8 {
    match plat.to_ascii_lowercase().as_str() {
        "x64" => 0,
        "arm64" => 1,
        "x86" => 2,
        _ => 3,
    }
}

fn pick_preferred_non_anycpu_pair(pairs: &[(Option<String>, String)]) -> Option<(Option<String>, String)> {
    if pairs.is_empty() || pairs.iter().any(|(_, p)| is_any_cpu(p)) {
        return None;
    }
    let mut ranked: Vec<(Option<String>, String)> = pairs
        .iter()
        .filter(|(_, p)| !p.trim().is_empty())
        .cloned()
        .collect();
    if ranked.is_empty() {
        return None;
    }
    ranked.sort_by(|a, b| {
        let debug_a = a
            .0
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case("debug"));
        let debug_b = b
            .0
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case("debug"));
        debug_b
            .cmp(&debug_a)
            .then_with(|| platform_rank(&a.1).cmp(&platform_rank(&b.1)))
            .then_with(|| a.1.cmp(&b.1))
    });
    ranked.into_iter().next()
}

fn infer_build_props_from_csproj(xml: &str) -> Option<(Option<String>, String)> {
    // Tier 1: Conditional `<ItemGroup Condition="...">...</ItemGroup>` blocks that
    // actually contain `<Reference` or `<ProjectReference`. Visual Studio projects
    // often keep empty boilerplate `Debug|AnyCPU` PropertyGroups while placing all
    // real DLL references inside `Debug|x64` ItemGroups.
    let mut ref_group_pairs = Vec::new();
    let lower = xml.to_ascii_lowercase();
    let mut search_pos = 0usize;
    while let Some(rel_start) = lower[search_pos..].find("<itemgroup") {
        let start = search_pos + rel_start;
        let Some(open_end_rel) = lower[start..].find('>') else {
            break;
        };
        let open_end = start + open_end_rel;
        let open_tag = &xml[start..=open_end];
        let body_start = open_end + 1;
        let Some(close_rel) = lower[body_start..].find("</itemgroup>") else {
            search_pos = body_start;
            continue;
        };
        let close_start = body_start + close_rel;
        let body_lower = &lower[body_start..close_start];
        if (body_lower.contains("<reference") || body_lower.contains("<projectreference"))
            && let Some(cond) = extract_xml_attr(open_tag, "condition")
            && let Some(pair) = parse_msbuild_condition_pair(&cond)
        {
            ref_group_pairs.push(pair);
        }
        search_pos = close_start + "</itemgroup>".len();
    }
    if let Some(chosen) = pick_preferred_non_anycpu_pair(&ref_group_pairs) {
        return Some(chosen);
    }

    // Tier 2a: Explicit `<Platforms>x64;x86</Platforms>` without `AnyCPU`.
    if let Some(raw_platforms) = extract_xml_tag_text(xml, "platforms") {
        let pairs: Vec<(Option<String>, String)> = raw_platforms
            .split(';')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| (None, p.to_string()))
            .collect();
        if let Some(chosen) = pick_preferred_non_anycpu_pair(&pairs) {
            return Some(chosen);
        }
    }

    // Tier 2b: Project-wide `Condition` attributes matching `$(Configuration)|$(Platform)`
    // or `$(Platform)` when no `AnyCPU` condition exists anywhere in the project.
    let mut all_cond_pairs = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("condition=") {
        let attr_start = pos + rel;
        let slice = &xml[attr_start..];
        if let Some(cond) = extract_xml_attr(slice, "condition")
            && let Some(pair) = parse_msbuild_condition_pair(&cond)
        {
            all_cond_pairs.push(pair);
        }
        pos = attr_start + "condition=".len();
    }
    if let Some(chosen) = pick_preferred_non_anycpu_pair(&all_cond_pairs) {
        return Some(chosen);
    }

    // Tier 2c: Unconditional `<PlatformTarget>x64</PlatformTarget>` when no `AnyCPU`
    // condition was found above.
    if all_cond_pairs.is_empty()
        && let Some(target) = extract_xml_tag_text(xml, "platformtarget")
    {
        let trimmed = target.trim();
        if !trimmed.is_empty() && !is_any_cpu(trimmed) {
            return Some((None, trimmed.to_string()));
        }
    }

    None
}

fn infer_build_props_from_sln(sln_text: &str) -> Option<(Option<String>, String)> {
    let mut in_section = false;
    let mut pairs = Vec::new();
    for line in sln_text.lines() {
        let trimmed = line.trim();
        if trimmed
            .to_ascii_lowercase()
            .starts_with("globalsection(solutionconfigurationplatforms)")
        {
            in_section = true;
            continue;
        }
        if in_section {
            if trimmed.eq_ignore_ascii_case("endglobalsection") {
                break;
            }
            if let Some((lhs, _)) = trimmed.split_once('=')
                && let Some((cfg, plat)) = lhs.trim().split_once('|')
            {
                let cfg = cfg.trim();
                let plat = plat.trim();
                if !cfg.is_empty() && !plat.is_empty() {
                    pairs.push((Some(cfg.to_string()), plat.to_string()));
                }
            }
        }
    }
    pick_preferred_non_anycpu_pair(&pairs)
}

fn extract_xml_attr(text: &str, attr_name: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let needle = format!("{}=", attr_name.to_ascii_lowercase());
    let idx = lower.find(&needle)?;
    let rest = text[idx + needle.len()..].trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let after_quote = &rest[quote.len_utf8()..];
    let end = after_quote.find(quote)?;
    Some(after_quote[..end].to_string())
}

fn extract_xml_tag_text(xml: &str, tag_name: &str) -> Option<String> {
    let lower = xml.to_ascii_lowercase();
    let open = format!("<{}>", tag_name.to_ascii_lowercase());
    let close = format!("</{}>", tag_name.to_ascii_lowercase());
    let start = lower.find(&open)? + open.len();
    let end = start + lower[start..].find(&close)?;
    Some(xml[start..end].trim().to_string())
}

/// Parse MSBuild conditions such as:
/// - `'$(Configuration)|$(Platform)'=='Debug|x64'`
/// - `'$(Configuration)|$(Platform)' == 'Release|x86'`
/// - `'$(Platform)'=='x64'`
fn parse_msbuild_condition_pair(cond: &str) -> Option<(Option<String>, String)> {
    let (lhs, rhs) = cond.split_once("==")?;
    let lhs_compact: String = lhs
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    let rhs_clean = rhs
        .trim()
        .trim_matches('\'')
        .trim_matches('"')
        .trim();
    if rhs_clean.is_empty() || rhs_clean.contains("$(") {
        return None;
    }

    let has_cfg = lhs_compact.contains("$(configuration)");
    let has_plat = lhs_compact.contains("$(platform)");
    if has_cfg && has_plat {
        let (cfg, plat) = rhs_clean.split_once('|')?;
        let cfg = cfg.trim();
        let plat = plat.trim();
        if cfg.is_empty() || plat.is_empty() {
            return None;
        }
        return Some((Some(cfg.to_string()), plat.to_string()));
    }
    if has_plat && !has_cfg {
        return Some((None, rhs_clean.to_string()));
    }
    None
}

fn find_nearest_file_with_ext(file_path: &Path, workspace_root: &Path, exts: &[&str]) -> Option<PathBuf> {
    let mut cursor = file_path.parent()?;
    loop {
        if let Ok(entries) = std::fs::read_dir(cursor) {
            let mut found: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| exts.iter().any(|want| e.eq_ignore_ascii_case(want)))
                })
                .collect();
            found.sort();
            if let Some(first) = found.into_iter().next() {
                return Some(canonical_or_owned(&first));
            }
        }
        if cursor == workspace_root || !cursor.starts_with(workspace_root) {
            break;
        }
        cursor = cursor.parent()?;
    }
    None
}

fn collect_ancestor_solutions(start_dir: &Path, workspace_root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut cursor = start_dir;
    loop {
        out.extend(collect_immediate_solutions(cursor));
        if cursor == workspace_root || !cursor.starts_with(workspace_root) {
            break;
        }
        let Some(parent) = cursor.parent() else {
            break;
        };
        cursor = parent;
    }
    out
}

fn collect_immediate_solutions(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("sln") || e.eq_ignore_ascii_case("slnx"))
        })
        .map(|p| canonical_or_owned(&p))
        .collect();
    found.sort();
    found
}

/// Check whether a `.sln` or `.slnx` file references `project_path`.
pub fn solution_references_project(solution_path: &Path, project_path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(solution_path) else {
        return false;
    };
    let Some(sln_dir) = solution_path.parent() else {
        return false;
    };
    let target = canonical_or_owned(project_path);
    let ext = solution_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");

    if ext.eq_ignore_ascii_case("slnx") {
        // XML format: <Project Path="foo/bar.csproj" />
        for segment in text.split("Path=\"") .skip(1) {
            if let Some(rel) = segment.split('"').next() {
                let candidate = sln_dir.join(rel.replace('\\', "/"));
                if canonical_or_owned(&candidate) == target {
                    return true;
                }
            }
        }
        return false;
    }

    // Classic `.sln` format:
    // Project("{...}") = "Name", "SubDir\MyProj.csproj", "{GUID}"
    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("Project(") {
            continue;
        }
        let quoted: Vec<&str> = trimmed.split('"').collect();
        // quoted[0]="Project(", [1]=typeGuid, [2]=") = ", [3]=name, [4]=", ", [5]=relPath
        if let Some(rel) = quoted.get(5)
            && rel.to_ascii_lowercase().ends_with(".csproj")
        {
            let candidate = sln_dir.join(rel.replace('\\', "/"));
            if canonical_or_owned(&candidate) == target {
                return true;
            }
        }
    }
    false
}

pub fn canonical_or_owned(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }
    #[cfg(not(windows))]
    {
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
    }
}

/// Summary of active languages for system/tool diagnostics.
pub fn builtin_extension_map() -> BTreeMap<&'static str, &'static str> {
    let mut map = BTreeMap::new();
    for preset in BUILTIN_PRESETS {
        for ext in preset.extensions {
            map.insert(*ext, preset.id);
        }
    }
    map
}
