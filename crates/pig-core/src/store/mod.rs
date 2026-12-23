//! SQLite storage: {data_dir}/store.sqlite
//! - sessions table: session index (pin/archive/title all write here)
//! - workspaces table: workspace registry (alias, hidden flag)
//! - api_usage table: per-logical-call usage/timing/outcome and provider response identifiers
//! - todos table: current session todo-list state (full upsert; the event stream no longer persists to JSONL)
//! - file_changes table: current session file-change state (upsert by path; rows deleted when the net change is zero)
//! - file_originals table: original-content snapshots of changed files (cross-restart diff baseline / revert)
//! - session_search_* tables: rebuildable message-granularity FTS5 index and JSONL file cursors

use std::path::{Path, PathBuf};

use pig_protocol::{SessionMeta, WorkspaceMeta};
use rusqlite::{Connection, params};

use crate::rollout::now_secs;

mod bots;
mod deletion;
mod execution;
pub use execution::ExecutionClaim;
mod experts;
mod notifications;
mod routines;
mod runtime;
mod search;
mod jobs;
mod team;
mod worktrees;
pub use search::{
    SearchBackfillReport, SessionSearchHit, SessionSearchQuery, backfill_session_search,
};
pub use jobs::BackgroundJob;
pub use team::{newly_unlocked_tasks, task_unsatisfied_deps};

/// Current SQLite schema version tracked via `PRAGMA user_version`.
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

fn init_schema(conn: &mut Connection) -> Result<(), String> {
    let current: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| format!("store.sqlite read user_version failed: {e}"))?;
    if current > CURRENT_SCHEMA_VERSION {
        return Err(format!(
            "store.sqlite schema version {current} is newer than supported version {CURRENT_SCHEMA_VERSION}"
        ));
    }
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("store.sqlite begin schema init failed: {e}"))?;
    if current < CURRENT_SCHEMA_VERSION {
        tx.execute_batch(BASELINE_SCHEMA)
            .map_err(|e| format!("store.sqlite baseline schema failed: {e}"))?;
        runtime::create_schema(&tx)?;
        let has_cache_write_col: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('api_usage') WHERE name = 'cache_write_tokens')",
                [],
                |row| row.get(0),
            )
            .unwrap_or(false);
        if !has_cache_write_col {
            tx.execute_batch(
                "ALTER TABLE api_usage ADD COLUMN cache_write_tokens INTEGER NOT NULL DEFAULT 0;",
            )
            .map_err(|e| format!("store.sqlite add api_usage.cache_write_tokens failed: {e}"))?;
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS provider_quota_snapshots (
                provider TEXT PRIMARY KEY,
                source TEXT NOT NULL,
                plan_name TEXT,
                windows_json TEXT NOT NULL,
                balance_text TEXT,
                updated_at_ms INTEGER NOT NULL
            );",
        )
        .map_err(|e| format!("store.sqlite create provider_quota_snapshots failed: {e}"))?;
        notifications::create_schema(&tx)?;
        experts::create_schema(&tx)?;
        search::create_schema(&tx)?;
        bots::create_schema(&tx)?;
        routines::create_schema(&tx)?;
        team::create_schema(&tx)?;
        worktrees::create_schema(&tx)?;
        tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)
            .map_err(|e| {
                format!("store.sqlite set user_version={CURRENT_SCHEMA_VERSION} failed: {e}")
            })?;
    } else {
        let has_channel_col: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name = 'channel_id')",
                [],
                |row| row.get(0),
            )
            .unwrap_or(false);
        if !has_channel_col {
            tx.execute_batch("ALTER TABLE sessions ADD COLUMN channel_id TEXT;")
                .map_err(|e| format!("store.sqlite add sessions.channel_id failed: {e}"))?;
        }
        let has_cache_write_col: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('api_usage') WHERE name = 'cache_write_tokens')",
                [],
                |row| row.get(0),
            )
            .unwrap_or(false);
        if !has_cache_write_col {
            tx.execute_batch(
                "ALTER TABLE api_usage ADD COLUMN cache_write_tokens INTEGER NOT NULL DEFAULT 0;",
            )
            .map_err(|e| format!("store.sqlite add api_usage.cache_write_tokens failed: {e}"))?;
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS provider_quota_snapshots (
                provider TEXT PRIMARY KEY,
                source TEXT NOT NULL,
                plan_name TEXT,
                windows_json TEXT NOT NULL,
                balance_text TEXT,
                updated_at_ms INTEGER NOT NULL
            );",
        )
        .map_err(|e| format!("store.sqlite create provider_quota_snapshots failed: {e}"))?;
        notifications::create_schema(&tx)?;
        experts::create_schema(&tx)?;
        team::create_schema(&tx)?;
        worktrees::create_schema(&tx)?;
        bots::seed_builtin_bots(&tx)?;
    }
    tx.commit()
        .map_err(|e| format!("store.sqlite commit schema init failed: {e}"))?;
    Ok(())
}

const BASELINE_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                title_source TEXT NOT NULL DEFAULT 'seed',
                cwd TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                archived INTEGER NOT NULL DEFAULT 0,
                provider_id TEXT,
                model_id TEXT,
                reasoning_level TEXT,
                plan_enabled INTEGER NOT NULL DEFAULT 0,
                -- Canonical PermissionSettings JSON (sandbox/approval/reviewer)
                permissions TEXT NOT NULL,
                bot_id TEXT,
                global INTEGER NOT NULL DEFAULT 0,
                remote_device_id TEXT,
                channel_id TEXT,
                worktree_repo_root TEXT,
                worktree_branch TEXT
            );
            CREATE TABLE IF NOT EXISTS workspaces (
                path TEXT NOT NULL,
                remote_device_id TEXT NOT NULL DEFAULT '',
                added_at INTEGER NOT NULL,
                alias TEXT,
                hidden INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (path, remote_device_id)
            );
            CREATE TABLE IF NOT EXISTS api_usage (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                started_at_ms INTEGER NOT NULL,
                source TEXT NOT NULL,
                turn_id TEXT,
                step INTEGER,
                agent_id TEXT,
                background INTEGER NOT NULL DEFAULT 0,
                provider TEXT NOT NULL,
                model TEXT NOT NULL,
                api_format TEXT NOT NULL,
                duration_ms INTEGER NOT NULL,
                ttft_ms INTEGER,
                usage_reported INTEGER NOT NULL DEFAULT 0,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                cache_write_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                reasoning_output_tokens INTEGER NOT NULL DEFAULT 0,
                used_tokens INTEGER NOT NULL DEFAULT 0,
                context_window INTEGER NOT NULL DEFAULT 0,
                finish TEXT NOT NULL,
                error TEXT,
                retry_count INTEGER NOT NULL DEFAULT 0,
                http_status INTEGER,
                request_id TEXT,
                trace_id TEXT,
                response_id TEXT,
                cf_ray TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_api_usage_started_at ON api_usage(started_at_ms);
            CREATE INDEX IF NOT EXISTS idx_api_usage_session ON api_usage(session_id);
            CREATE TABLE IF NOT EXISTS provider_quota_snapshots (
                provider TEXT PRIMARY KEY,
                source TEXT NOT NULL,
                plan_name TEXT,
                windows_json TEXT NOT NULL,
                balance_text TEXT,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS pending_queue (
                session_id TEXT PRIMARY KEY,
                items TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS execution_claims (
                session_id TEXT PRIMARY KEY,
                request_id TEXT NOT NULL,
                payload TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS execution_receipts (
                session_id TEXT NOT NULL,
                request_id TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                PRIMARY KEY (session_id, request_id)
            );
            CREATE TABLE IF NOT EXISTS session_deletions (
                session_id TEXT PRIMARY KEY,
                requested_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS todos (
                session_id TEXT PRIMARY KEY,
                items TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS file_changes (
                session_id TEXT NOT NULL,
                path TEXT NOT NULL,
                unified_diff TEXT NOT NULL,
                additions INTEGER NOT NULL,
                deletions INTEGER NOT NULL,
                PRIMARY KEY (session_id, path)
            );
            CREATE TABLE IF NOT EXISTS background_jobs (
                session_id TEXT NOT NULL,
                task_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                agent_id TEXT,
                command TEXT NOT NULL,
                state TEXT NOT NULL,
                exit_code INTEGER,
                reason TEXT,
                detached INTEGER NOT NULL,
                output_path TEXT,
                output_tail TEXT NOT NULL,
                record_path TEXT,
                result_path TEXT,
                started_at_ms INTEGER NOT NULL,
                ended_at_ms INTEGER,
                turns INTEGER,
                model TEXT,
                run_id TEXT,
                parent_agent_id TEXT,
                delegation_depth INTEGER,
                profile TEXT,
                run_input_tokens INTEGER,
                run_cache_read_tokens INTEGER,
                run_output_tokens INTEGER,
                terminal_notification_suppressed INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (session_id, task_id)
            );
            CREATE INDEX IF NOT EXISTS idx_background_jobs_session
                ON background_jobs(session_id, started_at_ms);
            CREATE TABLE IF NOT EXISTS file_originals (
                session_id TEXT NOT NULL,
                path TEXT NOT NULL,
                content TEXT,
                PRIMARY KEY (session_id, path)
            );";

pub struct Store {
    conn: Connection,
}

fn is_sqlite_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(err, _)
            if matches!(
                err.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

impl Store {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(data_dir)
            .map_err(|e| format!("Failed to create data directory: {e}"))?;
        let path = data_dir.join("store.sqlite");
        // Concurrent openers (e.g. pig-daemon and pig-core) can hit SQLite's
        // immediate SQLITE_BUSY deadlock when upgrading SHARED -> EXCLUSIVE
        // during `PRAGMA journal_mode = WAL` or initial schema setup, which
        // bypasses `busy_timeout`. Retry with short backoff.
        let mut last_err = String::new();
        for attempt in 0..30u64 {
            match Self::open_once(&path) {
                Ok(store) => return Ok(store),
                Err((error, retryable)) if retryable && attempt + 1 < 30 => {
                    last_err = error;
                    std::thread::sleep(std::time::Duration::from_millis(20 + (attempt % 5) * 15));
                }
                Err((error, _)) => return Err(error),
            }
        }
        Err(last_err)
    }

    fn open_once(path: &Path) -> Result<Self, (String, bool)> {
        let mut conn = Connection::open(path).map_err(|e| {
            (
                format!("Failed to open store.sqlite {}: {e}", path.display()),
                is_sqlite_busy(&e),
            )
        })?;
        conn.pragma_update(None, "busy_timeout", 5000u64)
            .and_then(|_| conn.pragma_update(None, "journal_mode", "WAL"))
            .map_err(|e| (format!("store.sqlite pragma failed: {e}"), is_sqlite_busy(&e)))?;
        init_schema(&mut conn).map_err(|e| {
            let busy = e.contains("database is locked") || e.contains("database is busy");
            (e, busy)
        })?;
        if let Err(error) = search::ensure_schema(&conn) {
            // Search is derived state: a damaged virtual table must not prevent
            // sessions, usage and other durable stores from opening.
            tracing::error!("session search schema self-heal failed: {error}");
        }
        Ok(Self { conn })
    }

    pub fn schema_version(&self) -> Result<u32, String> {
        self.conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|e| format!("store.sqlite read user_version failed: {e}"))
    }

    // ---- Session index ----

    fn permissions_from_row(
        row: &rusqlite::Row,
    ) -> rusqlite::Result<pig_protocol::PermissionSettings> {
        let raw: String = row.get(12)?;
        serde_json::from_str(&raw).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                12,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })
    }

    fn session_from_row(row: &rusqlite::Row) -> rusqlite::Result<SessionMeta> {
        Ok(SessionMeta {
            id: row.get(0)?,
            title: row.get(1)?,
            title_source: pig_protocol::TitleSource::parse(&row.get::<_, String>(2)?),
            cwd: PathBuf::from(row.get::<_, String>(3)?),
            created_at: row.get(4)?,
            updated_at: row.get(5)?,
            pinned: row.get(6)?,
            archived: row.get(7)?,
            provider_id: row.get(8)?,
            model_id: row.get(9)?,
            reasoning_level: row.get(10)?,
            plan_enabled: row.get::<_, i64>(11)? != 0,
            permissions: Self::permissions_from_row(row)?,
            bot_id: row.get(13)?,
            global: row.get::<_, i64>(14)? != 0,
            remote_device_id: row.get(15)?,
            channel_id: row.get(16)?,
            worktree_repo_root: row.get::<_, Option<String>>(17)?.map(PathBuf::from),
            worktree_branch: row.get(18)?,
        })
    }

    const SESSION_COLUMNS: &'static str = "id, title, title_source, cwd, created_at, updated_at, pinned, archived, provider_id, model_id, reasoning_level, plan_enabled, permissions, bot_id, global, remote_device_id, channel_id, worktree_repo_root, worktree_branch";

    pub fn upsert_session(&self, meta: &SessionMeta) {
        let permissions_raw =
            serde_json::to_string(&meta.permissions).unwrap_or_else(|_| "{}".to_string());
        let wt_repo_root = meta
            .worktree_repo_root
            .as_ref()
            .map(|p| p.display().to_string());
        let result = self.conn.execute(
            "INSERT INTO sessions (id, title, title_source, cwd, created_at, updated_at, pinned, archived, provider_id, model_id, reasoning_level, plan_enabled, permissions, bot_id, global, remote_device_id, channel_id, worktree_repo_root, worktree_branch)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                title_source = excluded.title_source,
                cwd = excluded.cwd,
                created_at = excluded.created_at,
                updated_at = excluded.updated_at,
                pinned = excluded.pinned,
                archived = excluded.archived,
                provider_id = excluded.provider_id,
                model_id = excluded.model_id,
                reasoning_level = excluded.reasoning_level,
                plan_enabled = excluded.plan_enabled,
                permissions = excluded.permissions,
                bot_id = excluded.bot_id,
                global = excluded.global,
                remote_device_id = excluded.remote_device_id,
                channel_id = excluded.channel_id,
                worktree_repo_root = excluded.worktree_repo_root,
                worktree_branch = excluded.worktree_branch",
            params![
                meta.id,
                meta.title,
                meta.title_source.as_str(),
                meta.cwd.display().to_string(),
                meta.created_at,
                meta.updated_at,
                meta.pinned,
                meta.archived,
                meta.provider_id,
                meta.model_id,
                meta.reasoning_level,
                meta.plan_enabled,
                permissions_raw,
                meta.bot_id,
                meta.global,
                meta.remote_device_id,
                meta.channel_id,
                wt_repo_root,
                meta.worktree_branch,
            ],
        );
        // Write failures must not be silent (a missing column once dropped whole batches of new sessions): at least log at error level
        if let Err(error) = result {
            tracing::error!("upsert_session failed for {}: {error}", meta.id);
        }
    }

    /// Read-modify-write; no-op when the session does not exist.
    pub fn update_session(&self, id: &str, f: impl FnOnce(&mut SessionMeta)) {
        if let Some(mut meta) = self.get_session(id) {
            f(&mut meta);
            self.upsert_session(&meta);
        }
    }

    pub fn delete_session_checked(&mut self, id: &str) -> Result<(), pig_protocol::CoreError> {
        let transaction =
            self.conn
                .transaction()
                .map_err(|error| pig_protocol::CoreError::JobStore {
                    detail: error.to_string(),
                })?;
        let requested: bool = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM session_deletions WHERE session_id = ?1)",
                params![id],
                |row| row.get(0),
            )
            .map_err(|error| pig_protocol::CoreError::JobStore {
                detail: format!("Failed to verify session deletion request for {id}: {error}"),
            })?;
        if !requested {
            return Err(pig_protocol::CoreError::JobStore {
                detail: format!("Session {id} has no durable deletion request"),
            });
        }
        transaction
            .execute("DELETE FROM sessions WHERE id = ?1", params![id])
            .map_err(|error| pig_protocol::CoreError::JobStore {
                detail: format!("Failed to delete session {id}: {error}"),
            })?;
        for table in [
            "api_usage",
            "todos",
            "file_changes",
            "file_originals",
            "pending_queue",
            "execution_claims",
            "execution_receipts",
            "background_jobs",
            "session_notifications",
            "expert_attachments",
            "bot_participations",
            "runtime_agents",
            "runtime_runs",
            "runtime_attempts",
            "runtime_mailbox",
            "runtime_events",
            "runtime_meta",
        ] {
            transaction
                .execute(
                    &format!("DELETE FROM {table} WHERE session_id = ?1"),
                    params![id],
                )
                .map_err(|error| pig_protocol::CoreError::JobStore {
                    detail: format!("Failed to delete {table} for session {id}: {error}"),
                })?;
        }
        transaction
            .execute(
                "DELETE FROM session_deletions WHERE session_id = ?1",
                params![id],
            )
            .map_err(|error| pig_protocol::CoreError::JobStore {
                detail: format!("Failed to clear deletion request for session {id}: {error}"),
            })?;
        transaction
            .commit()
            .map_err(|error| pig_protocol::CoreError::JobStore {
                detail: error.to_string(),
            })?;
        if let Err(error) = self.delete_session_search(id) {
            // The durable session row is already gone and search queries exclude
            // it; a later backfill/rebuild can clear this derived residue.
            tracing::warn!(session_id = %id, %error, "session search cleanup failed");
        }
        Ok(())
    }

    pub fn get_session(&self, id: &str) -> Option<SessionMeta> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {} FROM sessions WHERE id = ?1",
                    Self::SESSION_COLUMNS
                ),
                params![id],
                Self::session_from_row,
            )
            .ok()
    }

    /// Sorted by updated_at descending (sidebar list order).
    pub fn sorted_sessions(&self) -> Vec<SessionMeta> {
        let mut stmt = match self.conn.prepare(&format!(
            "SELECT {} FROM sessions
             WHERE NOT EXISTS (
                 SELECT 1 FROM session_deletions WHERE session_id = sessions.id
             )
             ORDER BY updated_at DESC",
            Self::SESSION_COLUMNS
        )) {
            Ok(stmt) => stmt,
            Err(_) => return vec![],
        };
        let rows = stmt.query_map([], Self::session_from_row);
        match rows {
            Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
            Err(_) => vec![],
        }
    }

    /// The workspace's most recently active session (the seed for new-session model/mode/reasoning-level inheritance); archived sessions do not count as active
    pub fn latest_active_in_workspace(&self, cwd: &Path) -> Option<SessionMeta> {
        self.latest_active_in_workspace_for(cwd, None)
    }

    pub fn latest_active_in_workspace_for(
        &self,
        cwd: &Path,
        remote_device_id: Option<&str>,
    ) -> Option<SessionMeta> {
        let remote = remote_device_id.unwrap_or("");
        self.conn
            .query_row(
                &format!(
                    "SELECT {} FROM sessions
                     WHERE cwd = ?1 AND COALESCE(remote_device_id, '') = ?2 AND archived = 0
                     ORDER BY updated_at DESC LIMIT 1",
                    Self::SESSION_COLUMNS
                ),
                params![cwd.display().to_string(), remote],
                Self::session_from_row,
            )
            .ok()
    }

    // ---- Workspace registry ----

    pub fn workspaces(&self) -> Vec<WorkspaceMeta> {
        let mut stmt = match self.conn.prepare(
            "SELECT path, remote_device_id, added_at, alias, hidden FROM workspaces ORDER BY added_at",
        ) {
            Ok(stmt) => stmt,
            Err(_) => return vec![],
        };
        let rows = stmt.query_map([], |row| {
            let remote: String = row.get(1)?;
            Ok(WorkspaceMeta {
                path: PathBuf::from(row.get::<_, String>(0)?),
                remote_device_id: if remote.is_empty() { None } else { Some(remote) },
                added_at: row.get(2)?,
                alias: row.get(3)?,
                hidden: row.get(4)?,
            })
        });
        match rows {
            Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
            Err(_) => vec![],
        }
    }

    fn workspace(&self, path: &Path, remote_device_id: Option<&str>) -> Option<WorkspaceMeta> {
        let remote = remote_device_id.unwrap_or("");
        self.conn
            .query_row(
                "SELECT path, remote_device_id, added_at, alias, hidden FROM workspaces WHERE path = ?1 AND remote_device_id = ?2",
                params![path.display().to_string(), remote],
                |row| {
                    let remote: String = row.get(1)?;
                    Ok(WorkspaceMeta {
                        path: PathBuf::from(row.get::<_, String>(0)?),
                        remote_device_id: if remote.is_empty() { None } else { Some(remote) },
                        added_at: row.get(2)?,
                        alias: row.get(3)?,
                        hidden: row.get(4)?,
                    })
                },
            )
            .ok()
    }

    fn put_workspace(&self, meta: &WorkspaceMeta) {
        let remote = meta.remote_device_id.as_deref().unwrap_or("");
        let _ = self.conn.execute(
            "INSERT INTO workspaces (path, remote_device_id, added_at, alias, hidden)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(path, remote_device_id) DO UPDATE SET
                added_at = excluded.added_at,
                alias = excluded.alias,
                hidden = excluded.hidden",
            params![
                meta.path.display().to_string(),
                remote,
                meta.added_at,
                meta.alias,
                meta.hidden,
            ],
        );
    }

    /// Idempotent: if it already exists, only unhide it.
    pub fn add_workspace(&self, path: &Path) {
        self.add_workspace_for(path, None);
    }

    pub fn add_workspace_for(&self, path: &Path, remote_device_id: Option<&str>) {
        // Managed Git worktrees belong to their parent repository in the workspace sidebar,
        // never as separate top-level workspace folders.
        let effective_path = if remote_device_id.is_none() {
            self.find_worktree_for_path(path)
                .map(|wt| wt.repo_root)
                .unwrap_or_else(|| path.to_path_buf())
        } else {
            path.to_path_buf()
        };
        let path = effective_path.as_path();
        match self.workspace(path, remote_device_id) {
            Some(meta) if meta.hidden => {
                self.put_workspace(&WorkspaceMeta {
                    hidden: false,
                    ..meta
                });
            }
            Some(_) => {}
            None => self.put_workspace(&WorkspaceMeta {
                path: path.to_path_buf(),
                added_at: now_secs(),
                alias: None,
                hidden: false,
                remote_device_id: remote_device_id.map(str::to_string),
            }),
        }
    }

    /// Rename the display name; create the entry if missing. alias of None restores the default directory name.
    pub fn rename_workspace(&self, path: &Path, alias: Option<String>) {
        self.rename_workspace_for(path, None, alias);
    }

    pub fn rename_workspace_for(
        &self,
        path: &Path,
        remote_device_id: Option<&str>,
        alias: Option<String>,
    ) {
        let meta = match self.workspace(path, remote_device_id) {
            Some(meta) => WorkspaceMeta { alias, ..meta },
            None => WorkspaceMeta {
                path: path.to_path_buf(),
                added_at: now_secs(),
                alias,
                hidden: false,
                remote_device_id: remote_device_id.map(str::to_string),
            },
        };
        self.put_workspace(&meta);
    }

    /// Removing from the sidebar = mark hidden (entry and alias kept); create a hidden entry if missing.
    pub fn hide_workspace(&self, path: &Path) {
        self.hide_workspace_for(path, None);
    }

    pub fn hide_workspace_for(&self, path: &Path, remote_device_id: Option<&str>) {
        let meta = match self.workspace(path, remote_device_id) {
            Some(meta) if !meta.hidden => WorkspaceMeta {
                hidden: true,
                ..meta
            },
            Some(_) => return,
            None => WorkspaceMeta {
                path: path.to_path_buf(),
                added_at: now_secs(),
                alias: None,
                hidden: true,
                remote_device_id: remote_device_id.map(str::to_string),
            },
        };
        self.put_workspace(&meta);
    }

    /// Unhide; returns whether anything changed.
    pub fn unhide_workspace(&self, path: &Path) -> bool {
        self.unhide_workspace_for(path, None)
    }

    pub fn unhide_workspace_for(&self, path: &Path, remote_device_id: Option<&str>) -> bool {
        match self.workspace(path, remote_device_id) {
            Some(meta) if meta.hidden => {
                self.put_workspace(&WorkspaceMeta {
                    hidden: false,
                    ..meta
                });
                true
            }
            _ => false,
        }
    }

    // ---- Per-call API usage ----

    pub(crate) fn record_api_usage(&self, record: &crate::api_usage::ApiUsageRecord) {
        let result = self.conn.execute(
            "INSERT INTO api_usage (
                session_id, started_at_ms, source, turn_id, step, agent_id,
                background, provider, model, api_format, duration_ms, ttft_ms,
                usage_reported, input_tokens, cache_read_tokens, cache_write_tokens,
                output_tokens, reasoning_output_tokens, used_tokens, context_window,
                finish, error, retry_count, http_status, request_id, trace_id,
                response_id, cf_ray
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24,
                ?25, ?26, ?27, ?28
             )",
            params![
                record.session_id,
                record.started_at_ms,
                record.source,
                record.turn_id,
                record.step,
                record.agent_id,
                record.background,
                record.provider,
                record.model,
                record.api_format,
                record.duration_ms,
                record.ttft_ms,
                record.usage_reported,
                record.input_tokens,
                record.cache_read_tokens,
                record.cache_write_tokens,
                record.output_tokens,
                record.reasoning_output_tokens,
                record.used_tokens,
                record.context_window,
                record.finish,
                record.error,
                record.retry_count,
                record.response.http_status,
                record.response.request_id,
                record.response.trace_id,
                record.response.response_id,
                record.response.cf_ray,
            ],
        );
        if let Err(error) = result {
            tracing::error!("record_api_usage failed for {}: {error}", record.session_id);
        }
        if let Some(rate_limit) = record.response.rate_limit.as_ref() {
            let mut windows = Vec::new();
            if let (Some(limit), Some(remaining)) =
                (rate_limit.requests_limit, rate_limit.requests_remaining)
                && limit > 0
            {
                let used = limit.saturating_sub(remaining);
                windows.push(crate::usage::QuotaWindowSnapshot {
                    label: "requests".to_string(),
                    used_percent: (used as f64 / limit as f64 * 100.0).clamp(0.0, 100.0),
                    remaining: Some(remaining),
                    limit: Some(limit),
                    reset_at: rate_limit.requests_reset.clone(),
                });
            }
            if let (Some(limit), Some(remaining)) =
                (rate_limit.tokens_limit, rate_limit.tokens_remaining)
                && limit > 0
            {
                let used = limit.saturating_sub(remaining);
                windows.push(crate::usage::QuotaWindowSnapshot {
                    label: "tokens".to_string(),
                    used_percent: (used as f64 / limit as f64 * 100.0).clamp(0.0, 100.0),
                    remaining: Some(remaining),
                    limit: Some(limit),
                    reset_at: rate_limit.tokens_reset.clone(),
                });
            }
            if !windows.is_empty() {
                let snapshot = crate::usage::ProviderQuotaSnapshot {
                    provider: record.provider.clone(),
                    source: "http_headers".to_string(),
                    plan_name: None,
                    windows,
                    balance_text: None,
                    updated_at_ms: record.started_at_ms.saturating_add(record.duration_ms),
                };
                if let Err(error) = self.upsert_provider_quota_snapshot(&snapshot) {
                    tracing::warn!("upsert_provider_quota_snapshot failed: {error}");
                }
            }
        }
    }

    pub fn upsert_provider_quota_snapshot(
        &self,
        snapshot: &crate::usage::ProviderQuotaSnapshot,
    ) -> Result<(), String> {
        let windows_json = serde_json::to_string(&snapshot.windows)
            .map_err(|error| format!("serialize quota windows failed: {error}"))?;
        self.conn
            .execute(
                "INSERT INTO provider_quota_snapshots (
                    provider, source, plan_name, windows_json, balance_text, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(provider) DO UPDATE SET
                    source = excluded.source,
                    plan_name = COALESCE(excluded.plan_name, provider_quota_snapshots.plan_name),
                    windows_json = excluded.windows_json,
                    balance_text = COALESCE(excluded.balance_text, provider_quota_snapshots.balance_text),
                    updated_at_ms = excluded.updated_at_ms",
                params![
                    snapshot.provider,
                    snapshot.source,
                    snapshot.plan_name,
                    windows_json,
                    snapshot.balance_text,
                    snapshot.updated_at_ms,
                ],
            )
            .map_err(|error| format!("upsert provider_quota_snapshots failed: {error}"))?;
        Ok(())
    }

    /// Aggregate token usage, cache efficiency, billing-separated reference costs,
    /// breakdowns, and live quota snapshots.
    pub fn usage_report(
        &self,
        query: &crate::usage::UsageReportQuery,
        providers: &[pig_protocol::ProviderConfig],
        pricing: &std::collections::HashMap<String, pig_protocol::ModelRegistryInfo>,
        pricing_updated_at: Option<u64>,
    ) -> Result<crate::usage::UsageReport, String> {
        crate::usage::report(&self.conn, query, providers, pricing, pricing_updated_at)
    }

    /// One page of the per-call request log, newest first.
    pub fn request_log(
        &self,
        query: &crate::usage::RequestLogQuery,
        providers: &[pig_protocol::ProviderConfig],
        pricing: &std::collections::HashMap<String, pig_protocol::ModelRegistryInfo>,
    ) -> Result<crate::usage::RequestLogPage, String> {
        crate::usage::request_log(&self.conn, query, providers, pricing)
    }

    // ---- Session todos (current state, full upsert) ----

    pub fn set_todos(&self, session_id: &str, items_json: &str) {
        let _ = self.conn.execute(
            "INSERT INTO todos (session_id, items) VALUES (?1, ?2)
             ON CONFLICT(session_id) DO UPDATE SET items = excluded.items",
            params![session_id, items_json],
        );
    }

    /// No record -> None (the session has never written todos)
    pub fn get_todos(&self, session_id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT items FROM todos WHERE session_id = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .ok()
    }

    // ---- Pending message queue (queue+steer lanes, restored on reopen) ----

    pub fn set_pending(&self, session_id: &str, items_json: &str) {
        let _ = self.conn.execute(
            "INSERT INTO pending_queue (session_id, items) VALUES (?1, ?2)
             ON CONFLICT(session_id) DO UPDATE SET items = excluded.items",
            params![session_id, items_json],
        );
    }

    /// No record / empty queue -> None
    pub fn get_pending(&self, session_id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT items FROM pending_queue WHERE session_id = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .ok()
    }

    pub fn delete_pending(&self, session_id: &str) {
        let _ = self.conn.execute(
            "DELETE FROM pending_queue WHERE session_id = ?1",
            params![session_id],
        );
    }

    // ---- Session file changes (current state, upsert by path) ----

    /// A net change of zero (content reverted to the original) should go through delete_file_change by the caller.
    pub fn upsert_file_change(
        &self,
        session_id: &str,
        path: &str,
        unified_diff: &str,
        additions: u32,
        deletions: u32,
    ) {
        let _ = self.conn.execute(
            "INSERT INTO file_changes (session_id, path, unified_diff, additions, deletions)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(session_id, path) DO UPDATE SET
                unified_diff = excluded.unified_diff,
                additions = excluded.additions,
                deletions = excluded.deletions",
            params![session_id, path, unified_diff, additions, deletions],
        );
    }

    pub fn delete_file_change(&self, session_id: &str, path: &str) {
        let _ = self.conn.execute(
            "DELETE FROM file_changes WHERE session_id = ?1 AND path = ?2",
            params![session_id, path],
        );
    }

    /// (path, unified_diff, additions, deletions), sorted by path for stable replay order
    pub fn file_changes(&self, session_id: &str) -> Vec<(String, String, u32, u32)> {
        let mut stmt = match self.conn.prepare(
            "SELECT path, unified_diff, additions, deletions
             FROM file_changes WHERE session_id = ?1 ORDER BY path",
        ) {
            Ok(stmt) => stmt,
            Err(_) => return vec![],
        };
        let rows = stmt.query_map(params![session_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        });
        match rows {
            Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
            Err(_) => vec![],
        }
    }

    // ---- Original file snapshots (cross-restart diff baseline / revert) ----

    /// content of None means the file did not originally exist (revert deletes the newly created file)
    pub fn upsert_file_original(&self, session_id: &str, path: &str, content: Option<&str>) {
        let _ = self.conn.execute(
            "INSERT INTO file_originals (session_id, path, content) VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id, path) DO UPDATE SET content = excluded.content",
            params![session_id, path, content],
        );
    }

    pub fn delete_file_original(&self, session_id: &str, path: &str) {
        let _ = self.conn.execute(
            "DELETE FROM file_originals WHERE session_id = ?1 AND path = ?2",
            params![session_id, path],
        );
    }

    /// (path, original content; None = did not originally exist)
    pub fn file_originals(&self, session_id: &str) -> Vec<(String, Option<String>)> {
        let mut stmt = match self
            .conn
            .prepare("SELECT path, content FROM file_originals WHERE session_id = ?1")
        {
            Ok(stmt) => stmt,
            Err(_) => return vec![],
        };
        let rows = stmt.query_map(params![session_id], |row| Ok((row.get(0)?, row.get(1)?)));
        match rows {
            Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
            Err(_) => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_test_store(name: &str) -> (PathBuf, Store) {
        let dir =
            std::env::temp_dir().join(format!("pig-core-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let store = Store::open(&dir).expect("open store");
        (dir, store)
    }

    #[test]
    fn delete_session_cascades_all_tables() {
        let (_dir, mut store) = open_test_store("delete");
        let meta = SessionMeta {
            id: "s1".to_string(),
            title: "t".to_string(),
            title_source: pig_protocol::TitleSource::Custom,
            cwd: PathBuf::from("/w"),
            created_at: 1,
            updated_at: 1,
            pinned: false,
            archived: false,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: Default::default(),
            plan_enabled: false,
            bot_id: None,
            global: false,
            remote_device_id: None,
            channel_id: None,
            worktree_repo_root: None,
            worktree_branch: None,
        };
        store.upsert_session(&meta);
        store.record_api_usage(&crate::api_usage::ApiUsageRecord {
            session_id: "s1".to_string(),
            source: "main".to_string(),
            started_at_ms: 1,
            provider: "p".to_string(),
            model: "m".to_string(),
            input_tokens: 1,
            cache_read_tokens: 2,
            output_tokens: 3,
            reasoning_output_tokens: 4,
            ..Default::default()
        });
        store.set_todos("s1", "[]");
        store.upsert_file_change("s1", "a.rs", "d", 1, 1);
        store.upsert_file_original("s1", "a.rs", Some("old"));
        store
            .request_session_deletion("s1")
            .expect("request deletion");
        store.delete_session_checked("s1").expect("delete session");
        assert!(
            store.get_session("s1").is_none(),
            "the sessions row should be deleted"
        );
        assert!(
            store.sorted_sessions().is_empty(),
            "the list no longer contains the session"
        );
        assert!(
            store.get_todos("s1").is_none(),
            "todos should cascade-delete"
        );
        assert!(store.file_changes("s1").is_empty());
        assert!(store.file_originals("s1").is_empty());
        // Deleting again does not error (idempotent)
        store
            .request_session_deletion("s1")
            .expect("request deletion");
        store.delete_session_checked("s1").expect("delete session");
    }

    #[test]
    fn title_source_roundtrip() {
        let (_dir, store) = open_test_store("title-source");
        let mut meta = SessionMeta {
            id: "s1".to_string(),
            title: "t".to_string(),
            title_source: pig_protocol::TitleSource::Seed,
            cwd: PathBuf::from("/w"),
            created_at: 1,
            updated_at: 1,
            pinned: false,
            archived: false,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: Default::default(),
            plan_enabled: false,
            bot_id: None,
            global: false,
            remote_device_id: None,
            channel_id: None,
            worktree_repo_root: None,
            worktree_branch: None,
        };
        store.upsert_session(&meta);
        assert_eq!(
            store.get_session("s1").unwrap().title_source,
            pig_protocol::TitleSource::Seed
        );
        meta.title_source = pig_protocol::TitleSource::Generated;
        store.upsert_session(&meta);
        assert_eq!(
            store.get_session("s1").unwrap().title_source,
            pig_protocol::TitleSource::Generated
        );
        meta.title_source = pig_protocol::TitleSource::Custom;
        store.upsert_session(&meta);
        assert_eq!(
            store.get_session("s1").unwrap().title_source,
            pig_protocol::TitleSource::Custom,
            "the manual-rename source should persist"
        );
    }

    #[test]
    fn todos_upsert_and_read_back() {
        let (_dir, store) = open_test_store("todos");
        assert_eq!(store.get_todos("s1"), None, "None when nothing was written");
        store.set_todos("s1", "[{\"content\":\"a\",\"status\":\"pending\"}]");
        store.set_todos("s1", "[{\"content\":\"a\",\"status\":\"done\"}]");
        assert_eq!(
            store.get_todos("s1").as_deref(),
            Some("[{\"content\":\"a\",\"status\":\"done\"}]"),
            "the full upsert reads back the latest snapshot"
        );
        assert_eq!(store.get_todos("s2"), None, "isolated per session");
    }

    #[test]
    fn file_changes_upsert_delete_and_order() {
        let (_dir, store) = open_test_store("changes");
        store.upsert_file_change("s1", "b.rs", "diff-b", 1, 2);
        store.upsert_file_change("s1", "a.rs", "diff-a", 3, 4);
        store.upsert_file_change("s1", "b.rs", "diff-b2", 5, 6);
        let changes = store.file_changes("s1");
        assert_eq!(
            changes,
            vec![
                ("a.rs".to_string(), "diff-a".to_string(), 3, 4),
                ("b.rs".to_string(), "diff-b2".to_string(), 5, 6),
            ],
            "same-path upsert overwrites, sorted by path"
        );
        store.delete_file_change("s1", "a.rs");
        assert_eq!(
            store.file_changes("s1").len(),
            1,
            "only one row left after deletion"
        );
        assert!(store.file_changes("s2").is_empty(), "isolated per session");
    }

    #[test]
    fn file_originals_roundtrip_with_missing_file() {
        let (_dir, store) = open_test_store("originals");
        store.upsert_file_original("s1", "/w/exists.rs", Some("old content"));
        store.upsert_file_original("s1", "/w/new.rs", None);
        let mut originals = store.file_originals("s1");
        originals.sort();
        assert_eq!(
            originals,
            vec![
                ("/w/exists.rs".to_string(), Some("old content".to_string())),
                ("/w/new.rs".to_string(), None),
            ],
            "Some = original content, None = the file did not exist"
        );
        store.delete_file_original("s1", "/w/new.rs");
        assert_eq!(store.file_originals("s1").len(), 1);
    }

    #[test]
    fn api_usage_stores_each_call_and_cascades() {
        let (_dir, mut store) = open_test_store("api-usage");
        let mut first = crate::api_usage::ApiUsageRecord {
            session_id: "s1".to_string(),
            source: "main".to_string(),
            turn_id: Some("turn-1".to_string()),
            step: Some(1),
            provider: "provider".to_string(),
            model: "model".to_string(),
            api_format: "OpenAiChat".to_string(),
            started_at_ms: 1234,
            duration_ms: 45,
            ttft_ms: Some(12),
            finish: "tool_calls".to_string(),
            ..Default::default()
        };
        first.set_usage(Some(pig_provider::ProviderUsage {
            input: 10,
            cache_read: 20,
            cache_write: 5,
            output: 30,
            used: 65,
            total: 1000,
            reasoning_output: 4,
        }));
        first.response = pig_provider::ProviderResponseMetadata {
            http_status: Some(200),
            request_id: Some("request-1".to_string()),
            trace_id: Some("trace-1".to_string()),
            response_id: Some("response-1".to_string()),
            cf_ray: Some("ray-1".to_string()),
            rate_limit: None,
        };
        store.record_api_usage(&first);

        let second = crate::api_usage::ApiUsageRecord {
            session_id: "s1".to_string(),
            source: "main".to_string(),
            turn_id: Some("turn-1".to_string()),
            step: Some(2),
            provider: "provider".to_string(),
            model: "model".to_string(),
            api_format: "OpenAiChat".to_string(),
            started_at_ms: 1300,
            duration_ms: 5,
            finish: "error".to_string(),
            error: Some("boom".to_string()),
            ..Default::default()
        };
        store.record_api_usage(&second);

        let count: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM api_usage", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2, "two API steps in one turn remain separate rows");
        let row = store.conn.query_row(
            "SELECT turn_id, step, usage_reported, input_tokens, cache_read_tokens,
                    output_tokens, reasoning_output_tokens, used_tokens, context_window,
                    request_id, trace_id, response_id, cf_ray
             FROM api_usage WHERE step = 1",
            [],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                    row.get::<_, Option<String>>(12)?,
                ))
            },
        );
        let (
            turn_id,
            step,
            usage_reported,
            input,
            cache_read,
            output,
            reasoning,
            used,
            context_window,
            request_id,
            trace_id,
            response_id,
            cf_ray,
        ) = row.unwrap();
        assert_eq!(turn_id.as_deref(), Some("turn-1"));
        assert_eq!(step, Some(1));
        assert_eq!(usage_reported, 1);
        assert_eq!((input, cache_read, output), (10, 20, 30));
        assert_eq!((reasoning, used, context_window), (4, 65, 1000));
        assert_eq!(request_id.as_deref(), Some("request-1"));
        assert_eq!(trace_id.as_deref(), Some("trace-1"));
        assert_eq!(response_id.as_deref(), Some("response-1"));
        assert_eq!(cf_ray.as_deref(), Some("ray-1"));
        let missing_usage: i64 = store
            .conn
            .query_row(
                "SELECT usage_reported FROM api_usage WHERE step = 2",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(missing_usage, 0);

        store
            .request_session_deletion("s1")
            .expect("request deletion");
        store.delete_session_checked("s1").expect("delete session");
        let remaining: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM api_usage", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[test]
    fn sqlite_migrations_set_user_version_and_reject_future_versions() {
        let dir = std::env::temp_dir().join(format!(
            "pig-store-migrate-{}-{}",
            std::process::id(),
            crate::model_io::now_ms()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");

        // Fresh database stamps CURRENT_SCHEMA_VERSION and reopens idempotently.
        let store = Store::open(&dir).expect("open fresh store");
        assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
        drop(store);
        let reopened = Store::open(&dir).expect("reopen store");
        assert_eq!(reopened.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
        drop(reopened);

        // Future schema version fails closed instead of corrupting unknown tables.
        {
            let conn = Connection::open(dir.join("store.sqlite")).expect("raw conn");
            conn.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION + 1)
                .expect("bump future version");
        }
        let err = Store::open(&dir)
            .err()
            .expect("future schema version must be rejected");
        assert!(err.contains("newer than supported version"), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn worktree_sessions_group_under_parent_repo() {
        let (_dir, store) = open_test_store("wt-group");
        let repo_root = PathBuf::from("D:/Code/kimi-code-hud-rs");
        let wt_path = PathBuf::from("C:/Users/jin/.pigcode/worktrees/kimi-code-hud-rs/task-1");
        let wt = pig_protocol::ManagedWorktree {
            id: "wt-task-1".to_string(),
            repo_root: repo_root.clone(),
            repo_name: "kimi-code-hud-rs".to_string(),
            worktree_path: wt_path.clone(),
            branch: "pig/task-1".to_string(),
            base_branch: "main".to_string(),
            base_sha: "abc1234".to_string(),
            created_at_ms: 1,
            session_id: Some("s-wt".to_string()),
            bot_id: None,
        };
        store.insert_worktree(&wt).expect("insert worktree");

        // Adding the worktree path as a workspace maps to its parent repo_root.
        store.add_workspace(&wt_path);
        let ws = store.workspaces();
        assert_eq!(ws.len(), 1);
        assert_eq!(ws[0].path, repo_root);

        // Worktree metadata persists on SessionMeta even after the worktree row is deleted.
        let meta = SessionMeta {
            id: "s-wt".to_string(),
            title: "Worktree task".to_string(),
            title_source: pig_protocol::TitleSource::Seed,
            cwd: wt_path,
            created_at: 1,
            updated_at: 10,
            pinned: false,
            archived: false,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: Default::default(),
            plan_enabled: false,
            bot_id: None,
            global: false,
            remote_device_id: None,
            channel_id: None,
            worktree_repo_root: Some(repo_root.clone()),
            worktree_branch: Some("pig/task-1".to_string()),
        };
        store.upsert_session(&meta);
        let _ = store.delete_worktree("wt-task-1");
        let after_cleanup = store.get_session("s-wt").expect("get worktree session");
        assert_eq!(after_cleanup.worktree_repo_root, Some(repo_root));
        assert_eq!(after_cleanup.worktree_branch.as_deref(), Some("pig/task-1"));
    }
}
