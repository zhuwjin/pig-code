# Pig Code

Pig Code is a trusted, autonomous native engineering workbench with a pure Rust backend workspace and a pure TSX desktop client built on [NSH](https://nsh.dev/).

For product positioning, collaboration principles, and explicit scope boundaries, see [`docs/PRODUCT_VISION.md`](docs/PRODUCT_VISION.md).

## Key Capabilities

- **Project-First Workbench & Inline Diff Review**: Isolated Git worktree sessions (with `.worktreeinclude` controlled file copy / symlink sharing, disk usage accounting, and safe merged-worktree pruning), inline line-level Diff annotations, Stage/Commit/Push actions, and one-click GitHub PR failed-CI log diagnosis.
- **Persistent Bots, Worktree Dispatch & `@Expert` Review**:
  - Built-in **Orchestrator** (global control-plane coordinator) and **Architect** (systems design advisor), plus custom Bots with personal long-term memory, `allowed_folders` guardrails, and Routines (cron/webhook).
  - Every Bot can dispatch isolated project worktree sessions (`session_dispatch`) with asynchronous `SessionNotification` completion callbacks and zero-cache-loss `AskUserQuestion` triage before escalating to **Needs You**.
  - Deterministic `@Expert` invocation inside project sessions syncs incremental context and writes back append-only without breaking Prompt Cache.
- **Fail-Closed OS Sandbox & Guardian Approvals**: Tiered OS sandboxing across macOS (`sandbox-exec`), Linux (`bwrap` / opt-in Landlock), and Windows (PSEC / opt-in Restricted Token) with domain-allowlist egress proxy, Guardian policy auditing, and unified **Needs You** approval inbox. See [`docs/SANDBOX.md`](docs/SANDBOX.md).
- **Multi-Host & Relay Continuity**: Remote workspace execution via `pig-exec-server` (SSH, WSL, Docker) and zero-retention end-to-end encrypted `pig-relay`.
- **Signed Runtime Plugins**: Ed25519-verified `.pigpkg` packages running in an isolated `pig-plugin-host` QuickJS runtime. See [`docs/PLUGIN_SYSTEM.md`](docs/PLUGIN_SYSTEM.md).

## Workspace Layout

- **`crates/*`** — Pure Rust backend workspace (zero `nsh-*` dependencies):
  - `pig-core`: Core agent loop, tool system, OS sandbox, SQLite store, worktree manager, Bot/memory engine, and layer-agnostic `SessionNotification` mailbox.
  - `pig-daemon`: Long-lived local WebSocket daemon owning sessions, control-plane & expert routing, Team Channels, Routines, PTY terminals, FTS5 search, and the plugin runtime host.
  - `pig-protocol`: Shared wire protocol types across daemon, clients, plugins, and relay.
  - `pig-provider`: Multi-provider streaming LLM clients (OpenAI Chat/Responses, Anthropic Messages, mock selftest server).
  - `pig-plugin-host`: Standalone QuickJS (`quickjs-jit`) plugin engine and signed package verifier.
  - `pig-browser`: Headless CDP browser automation crate with strict loopback/URL policy.
  - `pig-exec-server`: Remote execution agent for SSH/WSL/Docker workspaces.
  - `pig-relay`: Zero-retention encrypted relay server for remote devices and clients.
  - `pig-tui`: Terminal UI client sharing live sessions with `pig-daemon`.
  - `pig-utils`: Shared path normalization and cross-platform utilities.
- **`apps/desktop/`** — Pure TSX NSH desktop client (`nsh init --template ts`, zero Rust code). Connects to `pig-daemon` over WebSocket (`app/daemon-client.ts`), manages reactive state in `app/store.ts`, and supports synced English / Simplified Chinese locales (`app/locales/`).
- **`sdk/pig-plugin/`** — Pure TypeScript plugin SDK (`pig/plugin`) executed by `pig-plugin-host`.

## Development

```sh
# Backend checks and tests
cargo check --all-targets
cargo test --workspace
cargo build --bin pig-daemon

# Desktop app (ensure target/debug is on PATH so pig-daemon can be launched)
cd apps/desktop
nsh check
nsh test
nsh run
```

## Worktree `.worktreeinclude`

Place a `.worktreeinclude` file at your repository root to carry gitignored files or shared dependency folders into newly created Pig Code worktrees:

```text
# Copy local environment files (bounded by safety limits)
.env.local
apps/desktop/.env

# Zero-copy link (Unix symlink / Windows directory junction)
link:node_modules
```

Paths are strictly confined to the repository root (absolute paths and `..` traversal are rejected), and copies enforce default size and file-count safety caps so worktree creation stays fast and bounded.

## Unified Plugins

Signed `.pigpkg` (and legacy `.nshpkg`) packages are verified and installed at runtime by `pig-daemon` without rebuilding or restarting the desktop app. `examples/moon-plugin` demonstrates a backend tool, command, local model provider, theme, Skill, and configuration. See [`docs/PLUGIN_SYSTEM.md`](docs/PLUGIN_SYSTEM.md).
