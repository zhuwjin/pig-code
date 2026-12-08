use pig_protocol::{Routine, RoutineRun, RoutineRunStatus};
use rusqlite::{Connection, OptionalExtension as _, params};

use super::Store;

pub(super) fn create_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS routines (
            routine_id TEXT PRIMARY KEY,
            bot_id TEXT,
            cwd TEXT,
            enabled INTEGER NOT NULL DEFAULT 1,
            next_run_at_ms INTEGER,
            payload_json TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_routines_bot ON routines(bot_id);
        CREATE INDEX IF NOT EXISTS idx_routines_cwd ON routines(cwd);
        CREATE INDEX IF NOT EXISTS idx_routines_due ON routines(enabled, next_run_at_ms);

        CREATE TABLE IF NOT EXISTS routine_runs (
            run_id TEXT PRIMARY KEY,
            routine_id TEXT NOT NULL,
            status TEXT NOT NULL,
            quiet INTEGER NOT NULL DEFAULT 0,
            started_at_ms INTEGER NOT NULL,
            ended_at_ms INTEGER,
            payload_json TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_routine_runs_routine
            ON routine_runs(routine_id, started_at_ms DESC);

        CREATE TABLE IF NOT EXISTS routine_webhook_deliveries (
            routine_id TEXT NOT NULL,
            delivery_id TEXT NOT NULL,
            received_at_ms INTEGER NOT NULL,
            PRIMARY KEY (routine_id, delivery_id)
        );
        "#,
    )
    .map_err(|error| format!("store.sqlite routines schema failed: {error}"))?;
    Ok(())
}

fn status_str(status: RoutineRunStatus) -> &'static str {
    match status {
        RoutineRunStatus::Running => "running",
        RoutineRunStatus::Succeeded => "succeeded",
        RoutineRunStatus::Quiet => "quiet",
        RoutineRunStatus::SkippedPrecheck => "skipped_precheck",
        RoutineRunStatus::Failed => "failed",
        RoutineRunStatus::TimedOut => "timed_out",
        RoutineRunStatus::Cancelled => "cancelled",
    }
}

impl Store {
    /// List persisted routines filtered optionally by `bot_id`, `cwd`, and/or `team_channel_id`.
    /// When `project_only` is true and `cwd` is `Some`, returns only standalone
    /// Project-mode routines (`bot_id IS NULL` and `team_channel_id IS NULL`) bound to that workspace.
    pub fn list_routines(
        &self,
        bot_id: Option<&str>,
        cwd: Option<&str>,
        project_only: bool,
    ) -> Vec<Routine> {
        self.list_routines_filtered(bot_id, cwd, None, project_only)
    }

    /// List persisted routines filtered optionally by `bot_id`, `cwd`, `team_channel_id`, and `project_only`.
    pub fn list_routines_filtered(
        &self,
        bot_id: Option<&str>,
        cwd: Option<&str>,
        team_channel_id: Option<&str>,
        project_only: bool,
    ) -> Vec<Routine> {
        let mut stmt = match self.conn.prepare(
            "SELECT payload_json FROM routines ORDER BY updated_at_ms DESC, routine_id ASC",
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map([], |row| row.get::<_, String>(0)) {
            Ok(rows) => rows,
            Err(_) => return Vec::new(),
        };
        rows.filter_map(Result::ok)
            .filter_map(|json| serde_json::from_str::<Routine>(&json).ok())
            .filter(|routine| {
                if project_only && (routine.bot_id.is_some() || routine.team_channel_id.is_some()) {
                    return false;
                }
                if let Some(target_channel) = team_channel_id
                    && routine.team_channel_id.as_deref() != Some(target_channel)
                {
                    return false;
                }
                if let Some(target_bot) = bot_id
                    && routine.bot_id.as_deref() != Some(target_bot)
                {
                    return false;
                }
                if let Some(target_cwd) = cwd
                    && routine.cwd.as_deref() != Some(target_cwd)
                {
                    return false;
                }
                true
            })
            .collect()
    }

    pub fn get_routine(&self, routine_id: &str) -> Option<Routine> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT payload_json FROM routines WHERE routine_id = ?1",
                params![routine_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        json.and_then(|raw| serde_json::from_str::<Routine>(&raw).ok())
    }

    pub fn upsert_routine(&self, routine: &Routine) -> Result<Routine, String> {
        crate::routines::validate_routine(routine)?;
        let payload_json = serde_json::to_string(routine).map_err(|error| error.to_string())?;
        self.conn
            .execute(
                r#"
                INSERT INTO routines (
                    routine_id, bot_id, cwd, enabled, next_run_at_ms, payload_json, updated_at_ms
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                ON CONFLICT(routine_id) DO UPDATE SET
                    bot_id = excluded.bot_id,
                    cwd = excluded.cwd,
                    enabled = excluded.enabled,
                    next_run_at_ms = excluded.next_run_at_ms,
                    payload_json = excluded.payload_json,
                    updated_at_ms = excluded.updated_at_ms
                "#,
                params![
                    &routine.routine_id,
                    &routine.bot_id,
                    &routine.cwd,
                    i64::from(routine.enabled),
                    routine.next_run_at_ms.map(|v| v as i64),
                    &payload_json,
                    routine.updated_at_ms as i64,
                ],
            )
            .map_err(|error| format!("upsert routine {} failed: {error}", routine.routine_id))?;
        Ok(routine.clone())
    }

    pub fn delete_routine(&self, routine_id: &str) -> Result<bool, String> {
        let _ = self.conn.execute(
            "DELETE FROM routine_runs WHERE routine_id = ?1",
            params![routine_id],
        );
        let _ = self.conn.execute(
            "DELETE FROM routine_webhook_deliveries WHERE routine_id = ?1",
            params![routine_id],
        );
        let changed = self
            .conn
            .execute(
                "DELETE FROM routines WHERE routine_id = ?1",
                params![routine_id],
            )
            .map_err(|error| format!("delete routine {routine_id} failed: {error}"))?;
        Ok(changed > 0)
    }

    /// Return all enabled routines whose `next_run_at_ms` is due (`<= now_ms`).
    pub fn due_routines(&self, now_ms: u64) -> Vec<Routine> {
        let mut stmt = match self.conn.prepare(
            r#"
            SELECT payload_json FROM routines
            WHERE enabled = 1 AND next_run_at_ms IS NOT NULL AND next_run_at_ms <= ?1
            ORDER BY next_run_at_ms ASC
            "#,
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map(params![now_ms as i64], |row| row.get::<_, String>(0)) {
            Ok(rows) => rows,
            Err(_) => return Vec::new(),
        };
        rows.filter_map(Result::ok)
            .filter_map(|raw| serde_json::from_str::<Routine>(&raw).ok())
            .collect()
    }

    pub fn upsert_routine_run(&self, run: &RoutineRun) -> Result<(), String> {
        let payload_json = serde_json::to_string(run).map_err(|error| error.to_string())?;
        self.conn
            .execute(
                r#"
                INSERT INTO routine_runs (
                    run_id, routine_id, status, quiet, started_at_ms, ended_at_ms, payload_json
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                ON CONFLICT(run_id) DO UPDATE SET
                    status = excluded.status,
                    quiet = excluded.quiet,
                    ended_at_ms = excluded.ended_at_ms,
                    payload_json = excluded.payload_json
                "#,
                params![
                    &run.run_id,
                    &run.routine_id,
                    status_str(run.status),
                    i64::from(run.quiet),
                    run.started_at_ms as i64,
                    run.ended_at_ms.map(|v| v as i64),
                    &payload_json,
                ],
            )
            .map_err(|error| format!("upsert routine run {} failed: {error}", run.run_id))?;
        Ok(())
    }

    pub fn list_routine_runs(&self, routine_id: &str, limit: usize) -> Vec<RoutineRun> {
        let limit = limit.clamp(1, 200) as i64;
        let mut stmt = match self.conn.prepare(
            r#"
            SELECT payload_json FROM routine_runs
            WHERE routine_id = ?1
            ORDER BY started_at_ms DESC
            LIMIT ?2
            "#,
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map(params![routine_id, limit], |row| row.get::<_, String>(0)) {
            Ok(rows) => rows,
            Err(_) => return Vec::new(),
        };
        rows.filter_map(Result::ok)
            .filter_map(|raw| serde_json::from_str::<RoutineRun>(&raw).ok())
            .collect()
    }

    /// List the most recent routine runs across all routines (newest first).
    pub fn list_recent_routine_runs(&self, limit: usize) -> Vec<RoutineRun> {
        let limit = limit.clamp(1, 200) as i64;
        let mut stmt = match self.conn.prepare(
            r#"
            SELECT payload_json FROM routine_runs
            ORDER BY started_at_ms DESC
            LIMIT ?1
            "#,
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map(params![limit], |row| row.get::<_, String>(0)) {
            Ok(rows) => rows,
            Err(_) => return Vec::new(),
        };
        rows.filter_map(Result::ok)
            .filter_map(|raw| serde_json::from_str::<RoutineRun>(&raw).ok())
            .collect()
    }

    /// Crash/restart recovery: mark any stale `Running` routine runs left over from
    /// a previous daemon process as `Failed` so history stays accurate.
    pub fn recover_interrupted_routine_runs(&self, now_ms: u64) -> usize {
        let mut stmt = match self
            .conn
            .prepare("SELECT payload_json FROM routine_runs WHERE status = 'running'")
        {
            Ok(stmt) => stmt,
            Err(_) => return 0,
        };
        let runs: Vec<RoutineRun> = match stmt.query_map([], |row| row.get::<_, String>(0)) {
            Ok(rows) => rows
                .filter_map(Result::ok)
                .filter_map(|raw| serde_json::from_str::<RoutineRun>(&raw).ok())
                .collect(),
            Err(_) => return 0,
        };
        let mut recovered = 0usize;
        for mut run in runs {
            run.status = RoutineRunStatus::Failed;
            run.ended_at_ms = Some(now_ms);
            run.error = Some("Daemon restarted before routine run completed".to_string());
            if self.upsert_routine_run(&run).is_ok() {
                recovered += 1;
            }
        }
        recovered
    }

    /// Atomically claim a webhook `delivery_id` for `routine_id`.
    /// Returns `Ok(true)` if newly claimed, `Ok(false)` if this delivery was already processed.
    pub fn claim_webhook_delivery(
        &self,
        routine_id: &str,
        delivery_id: &str,
        now_ms: u64,
    ) -> Result<bool, String> {
        let changed = self
            .conn
            .execute(
                r#"
                INSERT OR IGNORE INTO routine_webhook_deliveries (
                    routine_id, delivery_id, received_at_ms
                ) VALUES (?1, ?2, ?3)
                "#,
                params![routine_id, delivery_id, now_ms as i64],
            )
            .map_err(|error| format!("claim webhook delivery failed: {error}"))?;
        Ok(changed > 0)
    }
}
