use super::*;

impl Session {
    pub(super) fn emit(
        &mut self,
        build: impl FnOnce(String) -> Event,
        tx: &async_channel::Sender<Event>,
    ) {
        self.state.agents.touch_activity(&self.agent.id);
        let event = build(self.event_session_id().to_string());
        let event = match event {
            Event::Error {
                session_id,
                error,
                fatal,
            } => Event::Error {
                session_id,
                error: error.with_context(self.error_context()),
                fatal,
            },
            other => other,
        };
        emit_bg(self.event_session_id(), tx, |_| event);
    }

    fn error_context(&self) -> pig_protocol::CoreErrorContext {
        let run_id = self.agent.run.as_ref().and_then(|run| run.run_id.clone());
        let attempt = run_id.as_ref().and_then(|run_id| {
            self.state
                .agents
                .runtime_snapshot()
                .and_then(|snapshot| {
                    snapshot
                        .attempts
                        .into_iter()
                        .find(|attempt| &attempt.run_id == run_id)
                })
                .map(|attempt| attempt.attempt)
        });
        pig_protocol::CoreErrorContext {
            session_id: self.event_session_id().to_string(),
            agent_id: self.agent.id.clone(),
            run_id,
            attempt,
            call_id: None,
        }
    }

    pub(super) fn durable_history_failure(&self) -> Option<CoreError> {
        self.rollout_failure.clone().or_else(|| {
            self.subagent
                .as_ref()
                .and_then(|subagent| subagent.persist_failure.clone())
        })
    }

    pub(super) fn record(&mut self, record: &RolloutRecord) {
        let tool_result = matches!(record, RolloutRecord::ToolCall { .. });
        if self.rollout_failure.is_some() {
            // A previous durable append failed; appending more units would
            // leave the file diverging from memory with no way to repair it.
            return;
        }
        let rollout_path = self
            .rollout
            .as_ref()
            .map(|rollout| rollout.path().to_path_buf());
        let is_subagent = self.is_subagent();
        let mut search_record = None;
        let mut advance_search_cursor = false;
        let mut rebuild_search = false;
        let Some(rollout) = &mut self.rollout else {
            return;
        };
        match crate::rollout::ConversationStore::append(rollout, record) {
            Ok(()) if !is_subagent => {
                if matches!(record, RolloutRecord::Recall) {
                    rebuild_search = true;
                } else {
                    let indexed = crate::rollout::content_index_record(
                        record,
                        rollout.record_offset(),
                        crate::model_io::now_ms(),
                    );
                    if indexed.is_some() || matches!(record, RolloutRecord::TurnStats { .. }) {
                        advance_search_cursor = true;
                        search_record = indexed;
                    }
                }
            }
            Ok(()) => {}
            Err(structured) => {
                tracing::error!(
                    session_id = %self.agent.id,
                    error = ?structured,
                    "rollout append failed; later records for this session are not persisted"
                );
                self.rollout_failure = Some(structured);
            }
        }
        if self.rollout_failure.is_none()
            && !is_subagent
            && let Some(path) = rollout_path
        {
            let result = if rebuild_search {
                crate::rollout::read_content_index_snapshot(&path)
                    .map_err(|error| format!("read recalled session search snapshot: {error:?}"))
                    .and_then(|snapshot| {
                        self.store
                            .lock()
                            .expect("store lock")
                            .replace_session_search_snapshot(&snapshot, &path)
                    })
            } else if advance_search_cursor {
                self.store.lock().expect("store lock").index_session_record(
                    &self.agent.id,
                    &self.agent.cwd,
                    search_record.as_ref(),
                    &path,
                )
            } else {
                Ok(())
            };
            if let Err(error) = result {
                if rebuild_search {
                    let _ = self
                        .store
                        .lock()
                        .expect("store lock")
                        .delete_session_search(&self.agent.id);
                }
                tracing::warn!(session_id = %self.agent.id, %error, "derived session search update failed");
            }
        }
        if tool_result && self.rollout_failure.is_none() {
            self.sync_rollout();
        }
    }

    pub(super) fn persist_root_tool_starts(
        &mut self,
        calls: &[pig_provider::ToolCall],
        execution_ids: &[String],
        start: usize,
        end: usize,
    ) -> Result<(), CoreError> {
        for record in crate::rollout::tool_execution_start_records(calls, execution_ids, start, end)
        {
            self.record(&record);
        }
        self.sync_rollout();
        self.rollout_failure.clone().map_or(Ok(()), Err)
    }

    /// Request real durability (`sync_data`) for the records written so far.
    /// Called at tool-result, turn, compaction and recall boundaries, never per
    /// token or per stream event.
    pub(super) fn sync_rollout(&mut self) {
        if self.rollout_failure.is_some() {
            return;
        }
        let Some(rollout) = &mut self.rollout else {
            return;
        };
        if let Err(structured) = crate::rollout::ConversationStore::sync(rollout) {
            tracing::error!(
                session_id = %self.agent.id,
                error = ?structured,
                "rollout sync failed at a durable boundary"
            );
            self.rollout_failure = Some(structured);
        }
        if self.rollout_failure.is_none() {
            self.flush_delivery_receipts();
            if self.notification_reconcile_required
                && let Err(error) = self.reconcile_notification_history()
            {
                self.notification_delivery_failure = Some(error);
            }
        }
    }

    fn flush_delivery_receipts(&mut self) {
        let pending = self
            .delivery_receipts
            .lock()
            .expect("notification receipt lock")
            .iter()
            .filter(|(_, receipt)| !receipt.confirmed)
            .map(|(id, receipt)| (id.clone(), receipt.channel))
            .collect::<Vec<_>>();
        for (id, channel) in pending {
            let result = self.store.lock().expect("store lock").mark_delivered(
                std::slice::from_ref(&id),
                channel,
                crate::model_io::now_ms(),
            );
            match result {
                Ok(()) => {
                    if let Some(receipt) = self
                        .delivery_receipts
                        .lock()
                        .expect("notification receipt lock")
                        .get_mut(&id)
                    {
                        receipt.confirmed = true;
                    }
                }
                Err(error) => self.notification_delivery_failure = Some(error),
            }
        }
    }

    /// Surface durable-boundary failures without hiding a later outbox error
    /// behind an already-reported rollout error.
    pub(super) fn report_rollout_failure(&mut self, tx: &async_channel::Sender<Event>) {
        if !self.rollout_failure_reported
            && let Some(error) = self.rollout_failure.clone()
        {
            self.rollout_failure_reported = true;
            self.emit(
                |session_id| Event::Error {
                    session_id: Some(session_id),
                    error,
                    fatal: false,
                },
                tx,
            );
        }
        if let Some(error) = self.notification_delivery_failure.take() {
            self.emit(
                |session_id| Event::Error {
                    session_id: Some(session_id),
                    error,
                    fatal: false,
                },
                tx,
            );
        }
    }

    pub(super) fn record_prompt_snapshot(&mut self, text: &str) {
        let snapshot = crate::rollout::PromptSnapshot {
            text: text.to_string(),
            git_snapshot: self.git_snapshot.clone(),
            agents_prompt: self.agents_prompt.clone(),
            skills_prompt: self.skills_prompt.clone(),
            skills_state: self.prompt_skills_state.clone().unwrap_or_else(|| {
                skills_state_with_trust(&self.data_dir, self.trust.admits(&self.agent.cwd))
            }),
            memory_prompt: self.memory_prompt.clone(),
            memory_enabled: self.memory_enabled,
            profiles_summary: self.profiles_summary.clone(),
            date_frozen: self.date_frozen.clone(),
            reminders: crate::rollout::PromptReminderState {
                date: self.reminders.date.clone(),
                agents: self.reminders.agents.clone().unwrap_or_default(),
                memory: self.reminders.memory.clone().unwrap_or_default(),
                permissions: self.reminders.permissions.clone(),
                env_key: self.reminders.env_key.clone(),
                agents_reminded: self.reminders.agents.clone(),
                memory_reminded: self.reminders.memory.clone(),
                skills_reminded: self.reminders.skills.clone(),
            },
        };
        if self.recorded_prompt.as_ref() == Some(&snapshot) {
            return;
        }
        self.record(&RolloutRecord::PromptSnapshot {
            snapshot: snapshot.clone(),
        });
        self.recorded_prompt = Some(snapshot);
    }

    pub(super) fn settle_execution_claim(&mut self) {
        let Some(request_id) = self.run_state.execution_claim.clone() else {
            return;
        };
        let Some(store) = self.state.task_store.clone() else {
            self.run_state.execution_claim = None;
            return;
        };
        let result = store
            .lock()
            .expect("store lock")
            .clear_execution_claim(&self.event_session_id().to_string(), &request_id);
        match result {
            Ok(()) => self.run_state.execution_claim = None,
            Err(error) => {
                tracing::error!(%request_id, error = ?error, "failed to settle the execution claim");
                if self.rollout_failure.is_none() {
                    self.rollout_failure = Some(error);
                }
            }
        }
    }

    pub(super) fn touch_index(&mut self) {
        let id = self.agent.id.clone();
        self.store
            .lock()
            .expect("store lock")
            .update_session(&id, |meta| meta.updated_at = now_secs());
    }
}
