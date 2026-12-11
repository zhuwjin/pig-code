//! Durable asynchronous session notification inbox (`session_notifications` table).
//!
//! Layer-agnostic persistence for [`SessionNotification`] delivery, idempotency,
//! rollout reconciliation, and recall/retry semantics. Producer-specific state
//! (such as `background_jobs` or daemon `assignments`) lives in its own table.

use pig_protocol::{CoreError, DeliveryChannel, DeliveryState, SessionNotification};
use rusqlite::{Connection, params};

use super::Store;

fn notification_error(error: impl std::fmt::Display) -> CoreError {
    CoreError::JobStore {
        detail: error.to_string(),
    }
}

fn json<T: serde::Serialize>(value: &T) -> Result<String, CoreError> {
    serde_json::to_string(value).map_err(notification_error)
}

pub(super) fn create_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS session_notifications (
            notification_id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            source_key TEXT NOT NULL,
            status TEXT NOT NULL,
            payload TEXT NOT NULL,
            delivery_state TEXT NOT NULL,
            delivery_channel TEXT,
            created_at_ms INTEGER NOT NULL,
            delivered_at_ms INTEGER,
            last_error TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_session_notifications_pending
            ON session_notifications(session_id, delivery_state, created_at_ms);
        "#,
    )
    .map_err(|error| format!("store.sqlite session_notifications schema failed: {error}"))?;
    Ok(())
}

pub(super) fn schedule_notification_on(
    conn: &Connection,
    session_id: &str,
    notification: &SessionNotification,
) -> Result<(), CoreError> {
    conn.execute(
        "INSERT OR IGNORE INTO session_notifications (
            notification_id, session_id, source_key, status, payload,
            delivery_state, created_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, 'scheduled', ?6)",
        params![
            notification.id,
            session_id,
            notification.source_key(),
            notification.status.as_str(),
            json(notification)?,
            crate::model_io::now_ms() as i64,
        ],
    )
    .map_err(notification_error)?;
    Ok(())
}

impl Store {
    pub fn schedule_notification(
        &self,
        session_id: &str,
        notification: &SessionNotification,
    ) -> Result<(), CoreError> {
        schedule_notification_on(&self.conn, session_id, notification)
    }

    pub fn session_notification_exists(&self, notification_id: &str) -> Result<bool, CoreError> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM session_notifications WHERE notification_id = ?1)",
                params![notification_id],
                |row| row.get::<_, i64>(0),
            )
            .map(|exists| exists != 0)
            .map_err(notification_error)
    }

    pub fn pending_notifications(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionNotification>, CoreError> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT payload FROM session_notifications
                 WHERE session_id = ?1 AND delivery_state = 'scheduled'
                 ORDER BY created_at_ms, notification_id",
            )
            .map_err(notification_error)?;
        let rows = statement
            .query_map(params![session_id], |row| row.get::<_, String>(0))
            .map_err(notification_error)?;
        rows.map(|row| {
            let payload = row.map_err(notification_error)?;
            serde_json::from_str(&payload).map_err(notification_error)
        })
        .collect()
    }

    pub fn mark_delivered(
        &mut self,
        ids: &[String],
        channel: DeliveryChannel,
        timestamp_ms: u64,
    ) -> Result<(), CoreError> {
        if ids.is_empty() {
            return Ok(());
        }
        let transaction = self.conn.transaction().map_err(notification_error)?;
        for id in ids {
            transaction
                .execute(
                    "UPDATE session_notifications
                     SET delivery_state = 'delivered', delivery_channel = ?2,
                         delivered_at_ms = ?3, last_error = NULL
                     WHERE notification_id = ?1 AND delivery_state = 'scheduled'",
                    params![id, channel.as_str(), timestamp_ms as i64],
                )
                .map_err(notification_error)?;
        }
        transaction.commit().map_err(notification_error)
    }

    pub fn reconcile_delivered(
        &mut self,
        receipts: &[(String, DeliveryChannel)],
    ) -> Result<(), CoreError> {
        let transaction = self.conn.transaction().map_err(notification_error)?;
        for (id, channel) in receipts {
            transaction
                .execute(
                    "UPDATE session_notifications
                     SET delivery_state = 'delivered', delivery_channel = ?2,
                         delivered_at_ms = ?3, last_error = NULL
                     WHERE notification_id = ?1 AND delivery_state = 'scheduled'",
                    params![id, channel.as_str(), crate::model_io::now_ms() as i64],
                )
                .map_err(notification_error)?;
        }
        transaction.commit().map_err(notification_error)
    }

    pub fn reconcile_with_history(
        &mut self,
        session_id: &str,
        receipts: &[(String, DeliveryChannel)],
    ) -> Result<(), CoreError> {
        let transaction = self.conn.transaction().map_err(notification_error)?;
        for (id, channel) in receipts {
            transaction
                .execute(
                    "UPDATE session_notifications
                     SET delivery_state = 'delivered', delivery_channel = ?2,
                         delivered_at_ms = ?3, last_error = NULL
                     WHERE notification_id = ?1 AND delivery_state = 'scheduled'",
                    params![id, channel.as_str(), crate::model_io::now_ms() as i64],
                )
                .map_err(notification_error)?;
        }
        let delivered = {
            let mut statement = transaction
                .prepare(
                    "SELECT notification_id FROM session_notifications
                     WHERE session_id = ?1 AND delivery_state = 'delivered'",
                )
                .map_err(notification_error)?;
            let rows = statement
                .query_map(params![session_id], |row| row.get::<_, String>(0))
                .map_err(notification_error)?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(notification_error)?
        };
        for id in delivered {
            if !receipts.iter().any(|(receipt_id, _)| receipt_id == &id) {
                transaction
                    .execute(
                        "UPDATE session_notifications
                         SET delivery_state = 'scheduled', delivery_channel = NULL,
                             delivered_at_ms = NULL
                         WHERE notification_id = ?1",
                        params![id],
                    )
                    .map_err(notification_error)?;
            }
        }
        transaction.commit().map_err(notification_error)
    }

    pub fn reset_delivered_for_recall(&mut self, ids: &[String]) -> Result<(), CoreError> {
        let transaction = self.conn.transaction().map_err(notification_error)?;
        for id in ids {
            transaction
                .execute(
                    "UPDATE session_notifications
                     SET delivery_state = 'scheduled', delivery_channel = NULL,
                         delivered_at_ms = NULL
                     WHERE notification_id = ?1 AND delivery_state = 'delivered'",
                    params![id],
                )
                .map_err(notification_error)?;
        }
        transaction.commit().map_err(notification_error)
    }

    pub fn notification_delivery(
        &self,
        notification_id: &str,
    ) -> Result<Option<(DeliveryState, Option<DeliveryChannel>)>, CoreError> {
        self.conn
            .query_row(
                "SELECT delivery_state, delivery_channel FROM session_notifications
                 WHERE notification_id = ?1",
                params![notification_id],
                |row| {
                    let state = match row.get::<_, String>(0)?.as_str() {
                        "scheduled" => DeliveryState::Scheduled,
                        "delivered" => DeliveryState::Delivered,
                        other => {
                            return Err(rusqlite::Error::FromSqlConversionFailure(
                                0,
                                rusqlite::types::Type::Text,
                                format!("unknown delivery state: {other}").into(),
                            ));
                        }
                    };
                    let channel = match row.get::<_, Option<String>>(1)?.as_deref() {
                        None => None,
                        Some("automatic") => Some(DeliveryChannel::Automatic),
                        Some("job_wait") => Some(DeliveryChannel::JobWait),
                        Some(other) => {
                            return Err(rusqlite::Error::FromSqlConversionFailure(
                                1,
                                rusqlite::types::Type::Text,
                                format!("unknown delivery channel: {other}").into(),
                            ));
                        }
                    };
                    Ok((state, channel))
                },
            )
            .map(Some)
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(notification_error(other)),
            })
    }

    pub fn record_notification_error(
        &mut self,
        ids: &[String],
        detail: &str,
    ) -> Result<(), CoreError> {
        if ids.is_empty() {
            return Ok(());
        }
        let detail = detail.chars().take(4_000).collect::<String>();
        let transaction = self.conn.transaction().map_err(notification_error)?;
        for id in ids {
            transaction
                .execute(
                    "UPDATE session_notifications SET last_error = ?2
                     WHERE notification_id = ?1 AND delivery_state = 'scheduled'",
                    params![id, detail],
                )
                .map_err(notification_error)?;
        }
        transaction.commit().map_err(notification_error)
    }

    pub fn delete_session_notifications(&self, session_id: &str) -> Result<(), CoreError> {
        self.conn
            .execute(
                "DELETE FROM session_notifications WHERE session_id = ?1",
                params![session_id],
            )
            .map_err(notification_error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pig_protocol::{NotificationSeverity, NotificationSource, NotificationStatus};

    fn dispatched_notification() -> SessionNotification {
        SessionNotification {
            id: "dispatched:s1:s-wt:completed".into(),
            source: NotificationSource::DispatchedSession {
                target_session_id: "s-wt".into(),
                cwd: None,
                worktree_branch: Some("pig/wt/s-wt".into()),
                worktree_repo_root: None,
                additions: Some(10),
                deletions: Some(2),
                changed_files: Some(1),
            },
            status: NotificationStatus::Completed,
            severity: NotificationSeverity::Info,
            description: "Refactor auth".into(),
            title: "Dispatched session completed".into(),
            body: "Done".into(),
            duration_ms: Some(100),
            output: None,
        }
    }

    #[test]
    fn notification_delivery_is_idempotent_and_recallable() {
        let dir = std::env::temp_dir().join(format!(
            "pig-session-notify-store-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = Store::open(&dir).expect("open store");
        let notification = dispatched_notification();
        store
            .schedule_notification("s1", &notification)
            .expect("schedule");
        store
            .schedule_notification("s1", &notification)
            .expect("idempotent");
        assert_eq!(store.pending_notifications("s1").expect("pending").len(), 1);
        store
            .mark_delivered(
                std::slice::from_ref(&notification.id),
                DeliveryChannel::Automatic,
                20,
            )
            .expect("deliver");
        assert!(
            store
                .pending_notifications("s1")
                .expect("pending")
                .is_empty()
        );
        store
            .schedule_notification("s1", &notification)
            .expect("no reschedule");
        assert!(
            store
                .pending_notifications("s1")
                .expect("pending")
                .is_empty()
        );
        store
            .reset_delivered_for_recall(std::slice::from_ref(&notification.id))
            .expect("reset");
        assert_eq!(store.pending_notifications("s1").expect("pending").len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
