use pig_protocol::{
    Assignment, AssignmentEvent, AssignmentStatus, TeamChannel, TeamMessage, TeamMessageSearchHit,
    TeamSenderKind, TeamTask, TeamThread,
};
use rusqlite::{Connection, OptionalExtension as _, params};

use super::Store;

pub(super) fn create_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS assignments (
            assignment_id TEXT PRIMARY KEY,
            kind TEXT NOT NULL,
            channel_id TEXT,
            status TEXT NOT NULL,
            has_external_side_effect INTEGER NOT NULL DEFAULT 0,
            payload_json TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_assignments_status
            ON assignments(status, updated_at_ms DESC);
        CREATE INDEX IF NOT EXISTS idx_assignments_channel
            ON assignments(channel_id, updated_at_ms DESC);

        CREATE TABLE IF NOT EXISTS assignment_events (
            event_id TEXT PRIMARY KEY,
            assignment_id TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL,
            payload_json TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_assignment_events_assignment
            ON assignment_events(assignment_id, created_at_ms ASC);

        CREATE TABLE IF NOT EXISTS team_channels (
            channel_id TEXT PRIMARY KEY,
            payload_json TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS team_messages (
            message_id TEXT PRIMARY KEY,
            channel_id TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL,
            payload_json TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_team_messages_channel
            ON team_messages(channel_id, created_at_ms ASC);

        CREATE TABLE IF NOT EXISTS team_tasks (
            task_id TEXT PRIMARY KEY,
            channel_id TEXT NOT NULL,
            status TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            payload_json TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_team_tasks_channel
            ON team_tasks(channel_id, updated_at_ms DESC);

        CREATE TABLE IF NOT EXISTS team_member_sessions (
            channel_id TEXT NOT NULL,
            bot_id TEXT NOT NULL,
            session_id TEXT NOT NULL,
            last_seen_ms INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (channel_id, bot_id)
        );

        CREATE TABLE IF NOT EXISTS team_threads (
            thread_id TEXT PRIMARY KEY,
            channel_id TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_team_threads_channel
            ON team_threads(channel_id, updated_at_ms DESC);

        CREATE TABLE IF NOT EXISTS team_thread_member_sessions (
            channel_id TEXT NOT NULL,
            thread_id TEXT NOT NULL DEFAULT '',
            bot_id TEXT NOT NULL,
            session_id TEXT NOT NULL,
            last_seen_ms INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (channel_id, thread_id, bot_id)
        );
        "#,
    )
    .map_err(|error| format!("store.sqlite team/assignment schema failed: {error}"))?;
    let _ = conn.execute(
        "ALTER TABLE team_messages ADD COLUMN thread_id TEXT NOT NULL DEFAULT ''",
        [],
    );
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_team_messages_thread ON team_messages(channel_id, thread_id, created_at_ms ASC)",
        [],
    );
    let _ = conn.execute(
        r#"
        INSERT OR IGNORE INTO team_thread_member_sessions (channel_id, thread_id, bot_id, session_id, last_seen_ms)
        SELECT channel_id, '', bot_id, session_id, last_seen_ms FROM team_member_sessions
        "#,
        [],
    );
    Ok(())
}

fn assignment_status_str(status: AssignmentStatus) -> &'static str {
    match status {
        AssignmentStatus::Queued => "queued",
        AssignmentStatus::Running => "running",
        AssignmentStatus::Waiting => "waiting",
        AssignmentStatus::NeedsInput => "needs_input",
        AssignmentStatus::Completed => "completed",
        AssignmentStatus::Failed => "failed",
        AssignmentStatus::Cancelled => "cancelled",
    }
}

fn task_status_str(status: pig_protocol::TeamTaskStatus) -> &'static str {
    match status {
        pig_protocol::TeamTaskStatus::Todo => "todo",
        pig_protocol::TeamTaskStatus::InProgress => "in_progress",
        pig_protocol::TeamTaskStatus::Blocked => "blocked",
        pig_protocol::TeamTaskStatus::Done => "done",
        pig_protocol::TeamTaskStatus::Cancelled => "cancelled",
    }
}

fn assignment_kind_str(kind: pig_protocol::AssignmentKind) -> &'static str {
    match kind {
        pig_protocol::AssignmentKind::ControlPlaneDispatch => "control_plane_dispatch",
        pig_protocol::AssignmentKind::BotDelegation => "bot_delegation",
        pig_protocol::AssignmentKind::ChannelMemberTurn => "channel_member_turn",
    }
}

impl Store {
    pub fn create_assignment(
        &mut self,
        assignment: &Assignment,
        detail: &str,
    ) -> Result<Assignment, String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|error| format!("begin create_assignment tx failed: {error}"))?;
        let payload_json =
            serde_json::to_string(assignment).map_err(|error| error.to_string())?;
        tx.execute(
            r#"
            INSERT INTO assignments (
                assignment_id, kind, channel_id, status,
                has_external_side_effect, payload_json, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            "#,
            params![
                &assignment.assignment_id,
                assignment_kind_str(assignment.kind),
                &assignment.channel_id,
                assignment_status_str(assignment.status),
                i64::from(assignment.has_external_side_effect),
                &payload_json,
                assignment.updated_at_ms as i64,
            ],
        )
        .map_err(|error| format!("insert assignment failed: {error}"))?;

        let event = AssignmentEvent {
            event_id: format!("aev-{}-0", assignment.assignment_id),
            assignment_id: assignment.assignment_id.clone(),
            from_status: None,
            to_status: assignment.status,
            detail: detail.to_string(),
            created_at_ms: assignment.created_at_ms,
        };
        let event_json = serde_json::to_string(&event).map_err(|error| error.to_string())?;
        tx.execute(
            "INSERT INTO assignment_events (event_id, assignment_id, created_at_ms, payload_json) VALUES (?1, ?2, ?3, ?4)",
            params![&event.event_id, &event.assignment_id, event.created_at_ms as i64, &event_json],
        )
        .map_err(|error| format!("insert assignment event failed: {error}"))?;
        tx.commit()
            .map_err(|error| format!("commit create_assignment tx failed: {error}"))?;
        Ok(assignment.clone())
    }

    pub fn transition_assignment(
        &mut self,
        assignment_id: &str,
        next_status: AssignmentStatus,
        now_ms: u64,
        detail: &str,
        mutate: impl FnOnce(&mut Assignment),
    ) -> Result<Assignment, String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|error| format!("begin transition_assignment tx failed: {error}"))?;
        let raw: Option<String> = tx
            .query_row(
                "SELECT payload_json FROM assignments WHERE assignment_id = ?1",
                params![assignment_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let mut assignment: Assignment = raw
            .ok_or_else(|| format!("assignment `{assignment_id}` not found"))
            .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))?;
        let previous = assignment.status;
        if previous.is_terminal() {
            return Err(format!(
                "assignment `{assignment_id}` is already terminal ({previous:?})"
            ));
        }
        assignment.status = next_status;
        assignment.updated_at_ms = now_ms;
        if next_status.is_terminal() {
            assignment.ended_at_ms = Some(now_ms);
        }
        mutate(&mut assignment);

        let payload_json =
            serde_json::to_string(&assignment).map_err(|error| error.to_string())?;
        tx.execute(
            r#"
            UPDATE assignments
            SET status = ?2, has_external_side_effect = ?3, payload_json = ?4, updated_at_ms = ?5
            WHERE assignment_id = ?1
            "#,
            params![
                assignment_id,
                assignment_status_str(assignment.status),
                i64::from(assignment.has_external_side_effect),
                &payload_json,
                assignment.updated_at_ms as i64,
            ],
        )
        .map_err(|error| format!("update assignment failed: {error}"))?;

        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM assignment_events WHERE assignment_id = ?1",
                params![assignment_id],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let event = AssignmentEvent {
            event_id: format!("aev-{assignment_id}-{count}"),
            assignment_id: assignment_id.to_string(),
            from_status: Some(previous),
            to_status: next_status,
            detail: detail.to_string(),
            created_at_ms: now_ms,
        };
        let event_json = serde_json::to_string(&event).map_err(|error| error.to_string())?;
        tx.execute(
            "INSERT INTO assignment_events (event_id, assignment_id, created_at_ms, payload_json) VALUES (?1, ?2, ?3, ?4)",
            params![&event.event_id, &event.assignment_id, event.created_at_ms as i64, &event_json],
        )
        .map_err(|error| format!("insert assignment event failed: {error}"))?;
        tx.commit()
            .map_err(|error| format!("commit transition_assignment tx failed: {error}"))?;
        Ok(assignment)
    }

    pub fn mark_assignment_external_side_effect(
        &mut self,
        assignment_id: &str,
        now_ms: u64,
        command_note: &str,
    ) -> Result<(), String> {
        let Some(mut assignment) = self.get_assignment(assignment_id) else {
            return Ok(());
        };
        if assignment.has_external_side_effect {
            return Ok(());
        }
        assignment.has_external_side_effect = true;
        assignment.updated_at_ms = now_ms;
        let payload_json =
            serde_json::to_string(&assignment).map_err(|error| error.to_string())?;
        let tx = self
            .conn
            .transaction()
            .map_err(|error| error.to_string())?;
        tx.execute(
            "UPDATE assignments SET has_external_side_effect = 1, payload_json = ?2, updated_at_ms = ?3 WHERE assignment_id = ?1",
            params![assignment_id, &payload_json, now_ms as i64],
        )
        .map_err(|error| error.to_string())?;
        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM assignment_events WHERE assignment_id = ?1",
                params![assignment_id],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let event = AssignmentEvent {
            event_id: format!("aev-{assignment_id}-{count}"),
            assignment_id: assignment_id.to_string(),
            from_status: Some(assignment.status),
            to_status: assignment.status,
            detail: format!("Recorded irreversible external side effect: {command_note}"),
            created_at_ms: now_ms,
        };
        let event_json = serde_json::to_string(&event).map_err(|error| error.to_string())?;
        tx.execute(
            "INSERT INTO assignment_events (event_id, assignment_id, created_at_ms, payload_json) VALUES (?1, ?2, ?3, ?4)",
            params![&event.event_id, &event.assignment_id, event.created_at_ms as i64, &event_json],
        )
        .map_err(|error| error.to_string())?;
        tx.commit().map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn get_assignment(&self, assignment_id: &str) -> Option<Assignment> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT payload_json FROM assignments WHERE assignment_id = ?1",
                params![assignment_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        raw.and_then(|s| serde_json::from_str::<Assignment>(&s).ok())
    }

    pub fn list_assignments(&self, channel_id: Option<&str>, limit: usize) -> Vec<Assignment> {
        let limit = limit.clamp(1, 200) as i64;
        let sql = if channel_id.is_some() {
            "SELECT payload_json FROM assignments WHERE channel_id = ?1 ORDER BY updated_at_ms DESC LIMIT ?2"
        } else {
            "SELECT payload_json FROM assignments ORDER BY updated_at_ms DESC LIMIT ?1"
        };
        let mut stmt = match self.conn.prepare(sql) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let raw_rows: Vec<String> = if let Some(cid) = channel_id {
            match stmt.query_map(params![cid, limit], |row| row.get::<_, String>(0)) {
                Ok(rows) => rows.filter_map(Result::ok).collect(),
                Err(_) => return Vec::new(),
            }
        } else {
            match stmt.query_map(params![limit], |row| row.get::<_, String>(0)) {
                Ok(rows) => rows.filter_map(Result::ok).collect(),
                Err(_) => return Vec::new(),
            }
        };
        raw_rows
            .into_iter()
            .filter_map(|raw| serde_json::from_str::<Assignment>(&raw).ok())
            .collect()
    }

    pub fn list_assignment_events(&self, assignment_id: &str) -> Vec<AssignmentEvent> {
        let mut stmt = match self.conn.prepare(
            "SELECT payload_json FROM assignment_events WHERE assignment_id = ?1 ORDER BY created_at_ms ASC, event_id ASC",
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let Ok(rows) = stmt.query_map(params![assignment_id], |row| row.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok)
            .filter_map(|raw| serde_json::from_str::<AssignmentEvent>(&raw).ok())
            .collect()
    }

    /// Startup recovery enforcing external side-effect idempotency:
    /// interrupted assignments are NEVER silently replayed. Those with recorded
    /// external side effects carry a distinct failure notice so initiators know
    /// not to blindly retry irreversible actions.
    pub fn recover_interrupted_assignments(&mut self, now_ms: u64) -> Vec<Assignment> {
        let ids: Vec<(String, bool)> = {
            let mut stmt = match self.conn.prepare(
                "SELECT assignment_id, has_external_side_effect FROM assignments WHERE status IN ('queued', 'running', 'waiting')",
            ) {
                Ok(stmt) => stmt,
                Err(_) => return Vec::new(),
            };
            match stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0))
            }) {
                Ok(rows) => rows.filter_map(Result::ok).collect(),
                Err(_) => Vec::new(),
            }
        };
        let mut recovered = Vec::new();
        for (id, had_side_effect) in ids {
            let reason = if had_side_effect {
                "Interrupted after irreversible external side effect; not auto-replayed to prevent duplicates."
            } else {
                "Daemon restarted before assignment completed."
            };
            if let Ok(updated) = self.transition_assignment(
                &id,
                AssignmentStatus::Failed,
                now_ms,
                reason,
                |a| {
                    a.error = Some(reason.to_string());
                },
            ) {
                recovered.push(updated);
            }
        }
        recovered
    }

    // ---- Team Channels, Messages, and Shared Task Board ----

    pub fn list_team_channels(&self) -> Vec<TeamChannel> {
        let mut stmt = match self
            .conn
            .prepare("SELECT payload_json FROM team_channels ORDER BY updated_at_ms DESC, channel_id ASC")
        {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok)
            .filter_map(|raw| serde_json::from_str::<TeamChannel>(&raw).ok())
            .collect()
    }

    pub fn get_team_channel(&self, channel_id: &str) -> Option<TeamChannel> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT payload_json FROM team_channels WHERE channel_id = ?1",
                params![channel_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        raw.and_then(|s| serde_json::from_str::<TeamChannel>(&s).ok())
    }

    pub fn upsert_team_channel(&self, channel: &TeamChannel) -> Result<TeamChannel, String> {
        if channel.channel_id.trim().is_empty() {
            return Err("channel_id cannot be empty".to_string());
        }
        if channel.name.trim().is_empty() {
            return Err("channel name cannot be empty".to_string());
        }
        let payload_json = serde_json::to_string(channel).map_err(|error| error.to_string())?;
        self.conn
            .execute(
                r#"
                INSERT INTO team_channels (channel_id, payload_json, updated_at_ms)
                VALUES (?1, ?2, ?3)
                ON CONFLICT(channel_id) DO UPDATE SET
                    payload_json = excluded.payload_json,
                    updated_at_ms = excluded.updated_at_ms
                "#,
                params![&channel.channel_id, &payload_json, channel.updated_at_ms as i64],
            )
            .map_err(|error| format!("upsert team channel failed: {error}"))?;
        Ok(channel.clone())
    }

    pub fn delete_team_channel(&self, channel_id: &str) -> Result<bool, String> {
        let _ = self.conn.execute(
            "DELETE FROM team_messages WHERE channel_id = ?1",
            params![channel_id],
        );
        let _ = self.conn.execute(
            "DELETE FROM team_tasks WHERE channel_id = ?1",
            params![channel_id],
        );
        let _ = self.conn.execute(
            "DELETE FROM team_member_sessions WHERE channel_id = ?1",
            params![channel_id],
        );
        let _ = self.conn.execute(
            "DELETE FROM team_thread_member_sessions WHERE channel_id = ?1",
            params![channel_id],
        );
        let _ = self.conn.execute(
            "DELETE FROM team_threads WHERE channel_id = ?1",
            params![channel_id],
        );
        let changed = self
            .conn
            .execute(
                "DELETE FROM team_channels WHERE channel_id = ?1",
                params![channel_id],
            )
            .map_err(|error| format!("delete team channel failed: {error}"))?;
        Ok(changed > 0)
    }

    pub fn list_team_threads(&self, channel_id: &str) -> Vec<TeamThread> {
        let mut stmt = match self.conn.prepare(
            "SELECT thread_id, channel_id, title, created_at_ms, updated_at_ms FROM team_threads WHERE channel_id = ?1 ORDER BY updated_at_ms DESC, created_at_ms DESC",
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let Ok(rows) = stmt.query_map(params![channel_id], |row| {
            Ok(TeamThread {
                thread_id: row.get(0)?,
                channel_id: row.get(1)?,
                title: row.get(2)?,
                created_at_ms: row.get::<_, i64>(3)?.max(0) as u64,
                updated_at_ms: row.get::<_, i64>(4)?.max(0) as u64,
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    }

    pub fn get_team_thread(&self, thread_id: &str) -> Option<TeamThread> {
        self.conn
            .query_row(
                "SELECT thread_id, channel_id, title, created_at_ms, updated_at_ms FROM team_threads WHERE thread_id = ?1",
                params![thread_id],
                |row| {
                    Ok(TeamThread {
                        thread_id: row.get(0)?,
                        channel_id: row.get(1)?,
                        title: row.get(2)?,
                        created_at_ms: row.get::<_, i64>(3)?.max(0) as u64,
                        updated_at_ms: row.get::<_, i64>(4)?.max(0) as u64,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn upsert_team_thread(&self, thread: &TeamThread) -> Result<TeamThread, String> {
        if thread.thread_id.trim().is_empty() {
            return Err("thread_id cannot be empty".to_string());
        }
        if thread.channel_id.trim().is_empty() {
            return Err("channel_id cannot be empty".to_string());
        }
        self.conn
            .execute(
                r#"
                INSERT INTO team_threads (thread_id, channel_id, title, created_at_ms, updated_at_ms)
                VALUES (?1, ?2, ?3, ?4, ?5)
                ON CONFLICT(thread_id) DO UPDATE SET
                    title = excluded.title,
                    updated_at_ms = excluded.updated_at_ms
                "#,
                params![
                    &thread.thread_id,
                    &thread.channel_id,
                    &thread.title,
                    thread.created_at_ms as i64,
                    thread.updated_at_ms as i64,
                ],
            )
            .map_err(|error| format!("upsert team thread failed: {error}"))?;
        Ok(thread.clone())
    }

    pub fn delete_team_thread(&self, thread_id: &str) -> Result<Option<String>, String> {
        let Some(existing) = self.get_team_thread(thread_id) else {
            return Ok(None);
        };
        let _ = self.conn.execute(
            "DELETE FROM team_messages WHERE channel_id = ?1 AND thread_id = ?2",
            params![&existing.channel_id, thread_id],
        );
        let _ = self.conn.execute(
            "DELETE FROM team_thread_member_sessions WHERE channel_id = ?1 AND thread_id = ?2",
            params![&existing.channel_id, thread_id],
        );
        let changed = self
            .conn
            .execute(
                "DELETE FROM team_threads WHERE thread_id = ?1",
                params![thread_id],
            )
            .map_err(|error| format!("delete team thread failed: {error}"))?;
        Ok((changed > 0).then_some(existing.channel_id))
    }

    pub fn append_team_message(&self, message: &TeamMessage) -> Result<TeamMessage, String> {
        let payload_json = serde_json::to_string(message).map_err(|error| error.to_string())?;
        let thread_key = message.thread_id.as_deref().unwrap_or("");
        self.conn
            .execute(
                r#"
                INSERT INTO team_messages (message_id, channel_id, thread_id, created_at_ms, payload_json)
                VALUES (?1, ?2, ?3, ?4, ?5)
                "#,
                params![
                    &message.message_id,
                    &message.channel_id,
                    thread_key,
                    message.created_at_ms as i64,
                    &payload_json
                ],
            )
            .map_err(|error| format!("append team message failed: {error}"))?;
        if !thread_key.is_empty() {
            let _ = self.conn.execute(
                "UPDATE team_threads SET updated_at_ms = MAX(updated_at_ms, ?2) WHERE thread_id = ?1",
                params![thread_key, message.created_at_ms as i64],
            );
        }
        Ok(message.clone())
    }

    pub fn list_team_messages(&self, channel_id: &str, limit: usize) -> Vec<TeamMessage> {
        self.list_team_messages_in_thread(channel_id, None, limit)
    }

    pub fn list_team_messages_in_thread(
        &self,
        channel_id: &str,
        thread_id: Option<&str>,
        limit: usize,
    ) -> Vec<TeamMessage> {
        let limit = limit.clamp(1, 500) as i64;
        let thread_key = thread_id.unwrap_or("");
        let mut stmt = match self.conn.prepare(
            r#"
            SELECT payload_json FROM (
                SELECT payload_json, created_at_ms, message_id
                FROM team_messages
                WHERE channel_id = ?1 AND thread_id = ?2
                ORDER BY created_at_ms DESC, message_id DESC
                LIMIT ?3
            ) ORDER BY created_at_ms ASC, message_id ASC
            "#,
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let Ok(rows) = stmt.query_map(params![channel_id, thread_key, limit], |row| {
            row.get::<_, String>(0)
        }) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok)
            .filter_map(|raw| serde_json::from_str::<TeamMessage>(&raw).ok())
            .collect()
    }

    pub fn list_team_tasks(&self, channel_id: &str) -> Vec<TeamTask> {
        let mut stmt = match self.conn.prepare(
            "SELECT payload_json FROM team_tasks WHERE channel_id = ?1 ORDER BY updated_at_ms DESC, task_id ASC",
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let Ok(rows) = stmt.query_map(params![channel_id], |row| row.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok)
            .filter_map(|raw| serde_json::from_str::<TeamTask>(&raw).ok())
            .collect()
    }

    pub fn upsert_team_task(&self, task: &TeamTask) -> Result<TeamTask, String> {
        if task.task_id.trim().is_empty() {
            return Err("task_id cannot be empty".to_string());
        }
        if task.title.trim().is_empty() {
            return Err("task title cannot be empty".to_string());
        }
        let payload_json = serde_json::to_string(task).map_err(|error| error.to_string())?;
        self.conn
            .execute(
                r#"
                INSERT INTO team_tasks (task_id, channel_id, status, updated_at_ms, payload_json)
                VALUES (?1, ?2, ?3, ?4, ?5)
                ON CONFLICT(task_id) DO UPDATE SET
                    status = excluded.status,
                    updated_at_ms = excluded.updated_at_ms,
                    payload_json = excluded.payload_json
                "#,
                params![
                    &task.task_id,
                    &task.channel_id,
                    task_status_str(task.status),
                    task.updated_at_ms as i64,
                    &payload_json
                ],
            )
            .map_err(|error| format!("upsert team task failed: {error}"))?;
        Ok(task.clone())
    }

    pub fn delete_team_task(&self, task_id: &str) -> Result<bool, String> {
        let changed = self
            .conn
            .execute("DELETE FROM team_tasks WHERE task_id = ?1", params![task_id])
            .map_err(|error| format!("delete team task failed: {error}"))?;
        Ok(changed > 0)
    }

    pub fn get_team_member_session(&self, channel_id: &str, bot_id: &str) -> Option<(String, u64)> {
        self.get_team_member_session_in_thread(channel_id, None, bot_id)
    }

    pub fn get_team_member_session_in_thread(
        &self,
        channel_id: &str,
        thread_id: Option<&str>,
        bot_id: &str,
    ) -> Option<(String, u64)> {
        let thread_key = thread_id.unwrap_or("");
        self.conn
            .query_row(
                "SELECT session_id, last_seen_ms FROM team_thread_member_sessions WHERE channel_id = ?1 AND thread_id = ?2 AND bot_id = ?3",
                params![channel_id, thread_key, bot_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?.max(0) as u64)),
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn upsert_team_member_session(
        &self,
        channel_id: &str,
        bot_id: &str,
        session_id: &str,
        last_seen_ms: u64,
    ) -> Result<(), String> {
        self.upsert_team_member_session_in_thread(channel_id, None, bot_id, session_id, last_seen_ms)
    }

    pub fn upsert_team_member_session_in_thread(
        &self,
        channel_id: &str,
        thread_id: Option<&str>,
        bot_id: &str,
        session_id: &str,
        last_seen_ms: u64,
    ) -> Result<(), String> {
        let thread_key = thread_id.unwrap_or("");
        self.conn
            .execute(
                r#"
                INSERT INTO team_thread_member_sessions (channel_id, thread_id, bot_id, session_id, last_seen_ms)
                VALUES (?1, ?2, ?3, ?4, ?5)
                ON CONFLICT(channel_id, thread_id, bot_id) DO UPDATE SET
                    session_id = excluded.session_id,
                    last_seen_ms = excluded.last_seen_ms
                "#,
                params![channel_id, thread_key, bot_id, session_id, last_seen_ms as i64],
            )
            .map_err(|error| format!("upsert team member session failed: {error}"))?;
        Ok(())
    }

    pub fn get_team_message(&self, message_id: &str) -> Option<TeamMessage> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT payload_json FROM team_messages WHERE message_id = ?1",
                params![message_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        raw.and_then(|s| serde_json::from_str::<TeamMessage>(&s).ok())
    }

    /// Search human and Bot messages across all active Team Channels (main rooms and topic threads),
    /// returning newest matching snippets first.
    pub fn search_team_messages(&self, query: &str, limit: usize) -> Vec<TeamMessageSearchHit> {
        let needle = query.trim();
        if needle.is_empty() {
            return Vec::new();
        }
        let max_hits = limit.clamp(1, 50);
        let mut stmt = match self.conn.prepare(
            r#"
            SELECT m.payload_json
            FROM team_messages m
            INNER JOIN team_channels c ON c.channel_id = m.channel_id
            ORDER BY m.created_at_ms DESC, m.message_id DESC
            LIMIT 2000
            "#,
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        for raw in rows.flatten() {
            let Ok(msg) = serde_json::from_str::<TeamMessage>(&raw) else {
                continue;
            };
            if msg.sender_kind == TeamSenderKind::System {
                continue;
            }
            if let Some((before, hit, after)) = crate::rollout::content_snippet(&msg.content, needle)
            {
                hits.push(TeamMessageSearchHit {
                    message_id: msg.message_id,
                    channel_id: msg.channel_id,
                    thread_id: msg.thread_id,
                    sender_kind: msg.sender_kind,
                    sender_id: msg.sender_id,
                    sender_name: msg.sender_name,
                    before,
                    hit,
                    after,
                    created_at_ms: msg.created_at_ms,
                });
                if hits.len() >= max_hits {
                    break;
                }
            }
        }
        hits
    }
}
