#[derive(Clone, Debug, Default)]
pub(crate) struct SessionRunState {
    pub(crate) input: u64,
    pub(crate) cache_read: u64,
    pub(crate) output: u64,
    pub(crate) reasoning_output: u64,
    pub(crate) api_ms: u64,
    pub(crate) ttft_ms: u64,
    pub(crate) ttft_steps: u64,
    pub(crate) api_steps: u64,
    pub(crate) tool_ms: u64,
    pub(crate) timing: std::sync::Arc<super::timing::TurnTiming>,
    pub(crate) turn_started: Option<std::time::Instant>,
    pub(crate) turn_counter: u64,
    pub(crate) turns: usize,
    pub(crate) history: Vec<pig_protocol::PluginTurnStats>,
    pub(crate) active: bool,
    pub(crate) rate_started_at: Option<std::time::Instant>,
    pub(crate) rate_characters: u64,
    pub(crate) input_total: u64,
    pub(crate) cache_read_total: u64,
    pub(crate) output_total: u64,
    pub(crate) steps_total: u64,
    pub(crate) decode_ms_total: u64,
    /// Sliding window of the last 5 meaningful streaming steps `(output, decode_ms)`
    /// used to compute a smooth recent weighted decode speed without single-step spikes.
    pub(crate) recent_decode_steps: std::collections::VecDeque<(u64, u64)>,
    /// Sliding window of the last 5 streaming step TTFT readings (in ms).
    pub(crate) recent_ttft_steps: std::collections::VecDeque<u64>,
    pub(crate) last_total_tokens: Option<u64>,
    pub(crate) usage_turn_id: Option<String>,
    pub(crate) usage_anchor: Option<super::UsageAnchor>,
    pub(crate) overflow_recovered: bool,
    pub(crate) execution_claim: Option<String>,
}

const RECENT_DECODE_WINDOW: usize = 5;
const RECENT_DECODE_MIN_MS: u64 = 100;
const RECENT_DECODE_MIN_OUTPUT: u64 = 16;

impl SessionRunState {
    pub(crate) fn record_decode_step(&mut self, output: u64, decode_ms: u64) {
        if decode_ms == 0 || output == 0 {
            return;
        }
        self.decode_ms_total += decode_ms;
        self.record_recent_decode_step(output, decode_ms);
    }

    pub(crate) fn record_recent_decode_step(&mut self, output: u64, decode_ms: u64) {
        if decode_ms >= RECENT_DECODE_MIN_MS && output >= RECENT_DECODE_MIN_OUTPUT {
            self.recent_decode_steps.push_back((output, decode_ms));
            while self.recent_decode_steps.len() > RECENT_DECODE_WINDOW {
                self.recent_decode_steps.pop_front();
            }
        }
    }

    pub(crate) fn record_ttft_step(&mut self, ttft_ms: u64) {
        if ttft_ms == 0 {
            return;
        }
        self.recent_ttft_steps.push_back(ttft_ms);
        while self.recent_ttft_steps.len() > RECENT_DECODE_WINDOW {
            self.recent_ttft_steps.pop_front();
        }
    }

    pub(crate) fn recent_decode_totals(&self) -> (u64, u64) {
        self.recent_decode_steps
            .iter()
            .fold((0u64, 0u64), |(out_acc, ms_acc), &(out, ms)| {
                (out_acc.saturating_add(out), ms_acc.saturating_add(ms))
            })
    }

    pub(crate) fn recent_ttft_avg_ms(&self) -> u64 {
        let count = self.recent_ttft_steps.len() as u64;
        if count == 0 {
            return 0;
        }
        let sum: u64 = self
            .recent_ttft_steps
            .iter()
            .fold(0u64, |acc, &ms| acc.saturating_add(ms));
        (sum + count / 2) / count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_decode_window_keeps_last_five_valid_steps_and_filters_short_spikes() {
        let mut state = SessionRunState::default();
        // Tiny / buffered spikes do not pollute the recent 5-step window.
        state.record_decode_step(10, 500);
        state.record_decode_step(200, 40);
        assert_eq!(state.recent_decode_totals(), (0, 0));
        assert_eq!(state.decode_ms_total, 540);

        for i in 1..=6u64 {
            state.record_decode_step(i * 100, i * 1_000);
        }
        // Window retains steps 2..=6: output = 200+300+400+500+600 = 2000, ms = 20000.
        assert_eq!(state.recent_decode_steps.len(), 5);
        assert_eq!(state.recent_decode_totals(), (2_000, 20_000));
    }

    #[test]
    fn recent_ttft_window_averages_last_five_nonzero_steps() {
        let mut state = SessionRunState::default();
        state.record_ttft_step(0);
        assert_eq!(state.recent_ttft_avg_ms(), 0);

        for ms in [100, 200, 300, 400, 500, 600] {
            state.record_ttft_step(ms);
        }
        // Window retains [200, 300, 400, 500, 600] -> avg 400ms.
        assert_eq!(state.recent_ttft_steps.len(), 5);
        assert_eq!(state.recent_ttft_avg_ms(), 400);
    }
}
