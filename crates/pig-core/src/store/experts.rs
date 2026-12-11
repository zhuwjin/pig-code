//! SQLite persistence for project-session `@Expert` attachments (per-session
//! incremental sync watermarks) and Bot recent participation history.

use pig_protocol::{BotParticipation, ExpertAttachment};
use rusqlite::{Connection, OptionalExtension as _, params};

use super::Store;

pub(super) fn create_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS expert_attachments (
            session_id TEXT NOT NULL,
            bot_id TEXT NOT NULL,
            expert_session_id TEXT NOT NULL,
            last_synced_seq INTEGER NOT NULL DEFAULT 0,
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY (session_id, bot_id)
        );
        CREATE TABLE IF NOT EXISTS bot_participations (
            id TEXT PRIMARY KEY,
            bot_id TEXT NOT NULL,
            session_id TEXT NOT NULL,
            session_title TEXT NOT NULL DEFAULT '',
            cwd TEXT NOT NULL DEFAULT '',
            worktree_branch TEXT,
            kind TEXT NOT NULL,
            summary TEXT NOT NULL DEFAULT '',
            updated_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_bot_participations_bot
            ON bot_participations(bot_id, updated_at_ms DESC);
        "#,
    )
    .map_err(|error| format!("store.sqlite experts schema failed: {error}"))?;
    Ok(())
}

impl Store {
    pub fn get_expert_attachment(
        &self,
        session_id: &str,
        bot_id: &str,
    ) -> Option<ExpertAttachment> {
        self.conn
            .query_row(
                "SELECT session_id, bot_id, expert_session_id, last_synced_seq, updated_at_ms
                 FROM expert_attachments WHERE session_id = ?1 AND bot_id = ?2",
                params![session_id, bot_id],
                |row| {
                    Ok(ExpertAttachment {
                        session_id: row.get(0)?,
                        bot_id: row.get(1)?,
                        expert_session_id: row.get(2)?,
                        last_synced_seq: row.get::<_, i64>(3)?.max(0) as usize,
                        updated_at_ms: row.get::<_, i64>(4)?.max(0) as u64,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn upsert_expert_attachment(&self, attachment: &ExpertAttachment) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO expert_attachments (
                    session_id, bot_id, expert_session_id, last_synced_seq, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(session_id, bot_id) DO UPDATE SET
                    expert_session_id = excluded.expert_session_id,
                    last_synced_seq = excluded.last_synced_seq,
                    updated_at_ms = excluded.updated_at_ms",
                params![
                    attachment.session_id,
                    attachment.bot_id,
                    attachment.expert_session_id,
                    attachment.last_synced_seq as i64,
                    attachment.updated_at_ms as i64,
                ],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn upsert_bot_participation(&self, entry: &BotParticipation) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO bot_participations (
                    id, bot_id, session_id, session_title, cwd, worktree_branch, kind, summary, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(id) DO UPDATE SET
                    session_title = excluded.session_title,
                    cwd = excluded.cwd,
                    worktree_branch = excluded.worktree_branch,
                    kind = excluded.kind,
                    summary = excluded.summary,
                    updated_at_ms = excluded.updated_at_ms",
                params![
                    entry.id,
                    entry.bot_id,
                    entry.session_id,
                    entry.session_title,
                    entry.cwd,
                    entry.worktree_branch,
                    entry.kind,
                    entry.summary,
                    entry.updated_at_ms as i64,
                ],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn list_bot_participations(&self, bot_id: &str, limit: usize) -> Vec<BotParticipation> {
        let cap = limit.clamp(1, 100) as i64;
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, bot_id, session_id, session_title, cwd, worktree_branch, kind, summary, updated_at_ms
             FROM bot_participations
             WHERE bot_id = ?1
             ORDER BY updated_at_ms DESC
             LIMIT ?2",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![bot_id, cap], |row| {
            Ok(BotParticipation {
                id: row.get(0)?,
                bot_id: row.get(1)?,
                session_id: row.get(2)?,
                session_title: row.get(3)?,
                cwd: row.get(4)?,
                worktree_branch: row.get(5)?,
                kind: row.get(6)?,
                summary: row.get(7)?,
                updated_at_ms: row.get::<_, i64>(8)?.max(0) as u64,
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expert_attachments_and_bot_participations_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "pig-experts-store-{}-{}",
            std::process::id(),
            crate::model_io::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir).expect("open store");

        let attachment = ExpertAttachment {
            session_id: "s-proj-1".into(),
            bot_id: "pig-architect".into(),
            expert_session_id: "s-exp-1".into(),
            last_synced_seq: 12,
            updated_at_ms: 1000,
        };
        store
            .upsert_expert_attachment(&attachment)
            .expect("upsert attachment");
        assert_eq!(
            store.get_expert_attachment("s-proj-1", "pig-architect"),
            Some(attachment.clone())
        );

        let updated = ExpertAttachment {
            last_synced_seq: 19,
            updated_at_ms: 2000,
            ..attachment
        };
        store
            .upsert_expert_attachment(&updated)
            .expect("update watermark");
        assert_eq!(
            store
                .get_expert_attachment("s-proj-1", "pig-architect")
                .expect("loaded")
                .last_synced_seq,
            19
        );

        let p1 = BotParticipation {
            id: "pig-architect:s-proj-1:expert_mention".into(),
            bot_id: "pig-architect".into(),
            session_id: "s-proj-1".into(),
            session_title: "Auth refactor".into(),
            cwd: "/tmp/repo".into(),
            worktree_branch: Some("pig/auth".into()),
            kind: "expert_mention".into(),
            summary: "Reviewed token rotation invariants.".into(),
            updated_at_ms: 1000,
        };
        let p2 = BotParticipation {
            id: "pig-architect:s-proj-2:expert_mention".into(),
            bot_id: "pig-architect".into(),
            session_id: "s-proj-2".into(),
            session_title: "Billing queue".into(),
            cwd: "/tmp/billing".into(),
            worktree_branch: None,
            kind: "expert_mention".into(),
            summary: "Suggested idempotency key.".into(),
            updated_at_ms: 2000,
        };
        store.upsert_bot_participation(&p1).expect("p1");
        store.upsert_bot_participation(&p2).expect("p2");
        let list = store.list_bot_participations("pig-architect", 10);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].session_id, "s-proj-2");
        assert_eq!(list[1].session_id, "s-proj-1");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
