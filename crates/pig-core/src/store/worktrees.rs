use std::path::{Path, PathBuf};

use pig_protocol::ManagedWorktree;
use rusqlite::{Connection, OptionalExtension as _, params};

use super::Store;

pub(super) fn create_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS worktrees (
            id TEXT PRIMARY KEY,
            repo_root TEXT NOT NULL,
            repo_name TEXT NOT NULL,
            worktree_path TEXT NOT NULL UNIQUE,
            branch TEXT NOT NULL,
            base_branch TEXT NOT NULL,
            base_sha TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL,
            session_id TEXT,
            bot_id TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_worktrees_repo
            ON worktrees(repo_root, created_at_ms DESC);
        "#,
    )
    .map_err(|error| format!("store.sqlite worktrees schema failed: {error}"))?;
    Ok(())
}

const WORKTREE_COLUMNS: &str =
    "id, repo_root, repo_name, worktree_path, branch, base_branch, base_sha, created_at_ms, session_id, bot_id";

fn worktree_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ManagedWorktree> {
    Ok(ManagedWorktree {
        id: row.get(0)?,
        repo_root: PathBuf::from(row.get::<_, String>(1)?),
        repo_name: row.get(2)?,
        worktree_path: PathBuf::from(row.get::<_, String>(3)?),
        branch: row.get(4)?,
        base_branch: row.get(5)?,
        base_sha: row.get(6)?,
        created_at_ms: row.get::<_, i64>(7)?.max(0) as u64,
        session_id: row.get(8)?,
        bot_id: row.get(9)?,
    })
}

impl Store {
    pub fn insert_worktree(&self, wt: &ManagedWorktree) -> Result<(), String> {
        self.conn
            .execute(
                r#"
                INSERT OR REPLACE INTO worktrees (
                    id, repo_root, repo_name, worktree_path, branch,
                    base_branch, base_sha, created_at_ms, session_id, bot_id
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                "#,
                params![
                    wt.id,
                    wt.repo_root.to_string_lossy().as_ref(),
                    wt.repo_name,
                    wt.worktree_path.to_string_lossy().as_ref(),
                    wt.branch,
                    wt.base_branch,
                    wt.base_sha,
                    wt.created_at_ms as i64,
                    wt.session_id,
                    wt.bot_id,
                ],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn list_worktrees(&self, repo_root: Option<&Path>) -> Vec<ManagedWorktree> {
        if let Some(root) = repo_root {
            let normalized = pig_utils::paths::normalize_workspace_path(root);
            let root_str = normalized.to_string_lossy().to_string();
            let Ok(mut stmt) = self.conn.prepare(&format!(
                "SELECT {WORKTREE_COLUMNS} FROM worktrees WHERE repo_root = ?1 ORDER BY created_at_ms DESC"
            )) else {
                return Vec::new();
            };
            let Ok(rows) = stmt.query_map(params![root_str], worktree_from_row) else {
                return Vec::new();
            };
            rows.filter_map(Result::ok).collect()
        } else {
            let Ok(mut stmt) = self.conn.prepare(&format!(
                "SELECT {WORKTREE_COLUMNS} FROM worktrees ORDER BY created_at_ms DESC"
            )) else {
                return Vec::new();
            };
            let Ok(rows) = stmt.query_map([], worktree_from_row) else {
                return Vec::new();
            };
            rows.filter_map(Result::ok).collect()
        }
    }

    pub fn get_worktree(&self, id: &str) -> Option<ManagedWorktree> {
        self.conn
            .query_row(
                &format!("SELECT {WORKTREE_COLUMNS} FROM worktrees WHERE id = ?1"),
                params![id],
                worktree_from_row,
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn get_worktree_by_path(&self, path: &Path) -> Option<ManagedWorktree> {
        let normalized = pig_utils::paths::normalize_workspace_path(path);
        let path_str = normalized.to_string_lossy().to_string();
        self.conn
            .query_row(
                &format!("SELECT {WORKTREE_COLUMNS} FROM worktrees WHERE worktree_path = ?1"),
                params![path_str],
                worktree_from_row,
            )
            .optional()
            .ok()
            .flatten()
    }

    /// Resolve a managed worktree matching `path` exactly or as a parent directory
    /// (covers monorepo subdirectory worktree sessions as well as root worktree sessions).
    pub fn find_worktree_for_path(&self, path: &Path) -> Option<ManagedWorktree> {
        if let Some(exact) = self.get_worktree_by_path(path) {
            return Some(exact);
        }
        let normalized = pig_utils::paths::normalize_workspace_path(path);
        self.list_worktrees(None).into_iter().find(|wt| {
            let wt_norm = pig_utils::paths::normalize_workspace_path(&wt.worktree_path);
            normalized == wt_norm || normalized.starts_with(&wt_norm)
        })
    }

    pub fn list_worktrees_for_session(&self, session_id: &str) -> Vec<ManagedWorktree> {
        let Ok(mut stmt) = self.conn.prepare(&format!(
            "SELECT {WORKTREE_COLUMNS} FROM worktrees WHERE session_id = ?1 ORDER BY created_at_ms DESC"
        )) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![session_id], worktree_from_row) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    }

    pub fn detach_worktree_session(&self, id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE worktrees SET session_id = NULL WHERE id = ?1",
                params![id],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn delete_worktree(&self, id: &str) -> Result<bool, String> {
        let rows = self
            .conn
            .execute("DELETE FROM worktrees WHERE id = ?1", params![id])
            .map_err(|error| error.to_string())?;
        Ok(rows > 0)
    }
}
