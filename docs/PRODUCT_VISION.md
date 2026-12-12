# Pig Code — Product Vision & Design Constitution

> **Positioning:** A trusted, autonomous native engineering workbench built on Rust and NSH.

Pig Code is designed for software engineers who run parallel coding agents across local repositories, isolated Git worktrees, and remote hosts without sacrificing kernel-level security boundaries, prompt-cache efficiency, or native UI responsiveness.

---

## 1. Core Pillars

### 1.1 Project-First Workbench with Inline Code Review
- **Workspaces are the primary coding surface.** Every project session is a full-featured Coding Agent with local or remote file/shell tools, integrated terminal, right-pane Git diff review with inline line-level annotations, Stage/Commit/Push actions, and one-click PR/CI diagnosis.
- **Worktree-first isolation.** Parallel coding work runs in daemon-managed Git worktrees (`{data_dir}/worktrees/...`) so the user's primary checkout stays clean. `.worktreeinclude` accelerates setup with bounded file copies and zero-copy links (`link:`), while built-in disk accounting and safe pruning reclaim merged worktrees without risking unmerged work.
- **Internal parallelism without sidebar sprawl.** Within a project session, sub-tasks run via built-in `Agent` and `AgentSwarm` (optionally with `worktree: true`), keeping results consolidated in the active session instead of flooding the workspace list.

### 1.2 Persistent Bots as Specialized Managers & Advisors
- **Distinct roles, zero overlap with project Coding Agents.** Pig Code ships two built-in Bots — **Orchestrator** (global control-plane coordinator) and **Architect** (systems design advisor) — rather than a redundant generic coding Bot.
- **Clean capability separation (`BotCapabilities`):**
  - `session_dispatch` *(default `true`)*: Dispatch and supervise isolated project worktree sessions within `allowed_folders`, receive asynchronous `SessionNotification` callbacks on completion, and triage structured `AskUserQuestion` pauses.
  - `control_plane` *(default `false`; `true` for Orchestrator)*: Global administration across devices, Bot CRUD, and Team Channels.
  - `subagents` *(default `false` across all Bot presets)*: Explicit opt-in for heavy research/audit Bots so Bots never confuse `AgentSwarm` with dispatching isolated project sessions.
- **Deterministic `@Expert` consultation.** Inside any project session, `@Bot` routes a single turn to a specialist Bot with incremental rollout delta sync and append-only writeback — preserving the main session's Prompt Cache prefix — and returns to the project Coding Agent on the next turn.

### 1.3 Zero-Cache-Loss Supervision & Non-Negotiable Security Red Lines
- **Two distinct interruption classes:**
  - **Business / design decisions (`AskUserQuestion`):** Project sessions keep a 100% static tool list and system prompt (zero Prompt Cache invalidation). While supervised by an origin Bot and not yet taken over by the user, `pig-daemon` routes `QuestionRequested` to the origin Bot first (`ControlPlaneQuestionReply` / `ControlPlaneQuestionEscalate` with auto-escalation fallback and a per-dispatch reply cap). The moment the user sends a message or answers directly in the project session, supervision hands over to the user immediately.
  - **Security approvals (`ApprovalRequested`):** High-risk commands, out-of-workspace writes, and unknown outbound network domains **never** delegate to ordinary Bots. They flow strictly through the tiered OS sandbox (`docs/SANDBOX.md`) → independent **Guardian** policy audit → unified **Needs You** human inbox (carrying dispatch provenance so the user can approve or deny in one glance).

### 1.4 Native Performance & Transparent Multi-Host Continuity
- **Decoupled daemon architecture.** `pig-daemon` (pure Rust) owns sessions, SQLite + FTS5 search, PTY terminals, OS sandboxing, Routines, Team Channels, and the QuickJS plugin host. Clients (`apps/desktop/` built on NSH, `pig-tui`, and future native mobile clients over `pig-relay`) remain thin and interchangeable.
- **Zero-retention remote continuity.** Remote execution (`pig-exec-server` over SSH/WSL/Docker) and encrypted `pig-relay` tunnels keep source code, credentials, and conversation state on user-controlled machines.

---

## 2. Architecture Boundaries & What We Explicitly Will NOT Build

To keep Pig Code fast, legible, and trustworthy, we explicitly decline features that dilute the core workbench:

1. **No monolithic IDE / LSP / visual debugger clone.** Pig Code focuses on agent execution, inline diff review, commit/PR/CI loops, and terminal workflows — not reimplementing full editor intelligence or step-through debuggers.
2. **No sprawling generic SaaS template library.** Bots and Routines are grounded in engineering workflows (worktrees, reviews, CI triage, architecture memory, MCP/plugins), not hundreds of consumer marketing templates.
3. **No lowest-common-denominator CLI wrapper sprawl.** Pig Code owns its core agent loop (`pig-core`), tool schemas, OS sandbox, and notification mailbox natively so prefix caching, approvals, and worktree orchestration work reliably without brittle terminal scraping.
4. **No silent sandbox degradation or Bot-bypassed approvals.** Security tiers fail closed unless explicitly opted in, and high-risk approvals always remain under Guardian + human authority.
5. **No dynamic mid-session tool mutation.** Session tool schemas and system prompt prefixes stay frozen across turns to maximize Prompt Cache hit rates.
