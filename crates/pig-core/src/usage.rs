//! Aggregated token-usage, billing-separated reference cost, and request-log
//! reporting over per-call `api_usage` rows.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use pig_protocol::{
    ModelPricing, ModelRegistryInfo, ProviderBillingConfig, ProviderBillingMode, ProviderConfig,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

/// One rolling quota / rate-limit window snapshot for a provider.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QuotaWindowSnapshot {
    pub label: String,
    pub used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at: Option<String>,
}

/// Live quota / rate-limit status for one provider (captured automatically from
/// HTTP response headers or populated by future vendor quota plugins).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProviderQuotaSnapshot {
    pub provider: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_name: Option<String>,
    #[serde(default)]
    pub windows: Vec<QuotaWindowSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance_text: Option<String>,
    pub updated_at_ms: u64,
}

/// Headline totals and efficiency metrics for the selected filters & range.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageReportSummary {
    /// All-time tokens matching provider/model/workspace filters.
    pub total_tokens: u64,
    pub last_30_days_tokens: u64,
    pub last_7_days_tokens: u64,
    pub today_tokens: u64,
    /// Selected range token breakdown.
    pub range_tokens: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub request_count: u64,
    pub error_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_ttft_ms: Option<u64>,
    /// `cache_read / (input + cache_write + cache_read)` in `[0.0, 1.0]`.
    pub cache_hit_rate: f64,
    /// Estimated USD spend strictly for `billing.mode == api` providers.
    pub api_estimated_usd: f64,
    /// Reference API equivalent value strictly for `billing.mode == plan` providers.
    pub plan_equivalent_usd: f64,
    pub api_tokens: u64,
    pub plan_tokens: u64,
    pub free_tokens: u64,
    /// Tokens from API/Plan providers whose model had no models.dev pricing match.
    pub unpriced_tokens: u64,
}

/// One local calendar day's usage and separated billing values.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DailyUsageRow {
    pub day: String,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub requests: u64,
    pub api_estimated_usd: f64,
    pub plan_equivalent_usd: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProviderUsageBreakdown {
    pub provider: String,
    pub billing_mode: ProviderBillingMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_fee: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    pub tokens: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub requests: u64,
    pub cache_hit_rate: f64,
    pub estimated_usd: f64,
    pub pricing_matched: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelUsageBreakdown {
    pub provider: String,
    pub model: String,
    pub billing_mode: ProviderBillingMode,
    pub tokens: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub requests: u64,
    pub cache_hit_rate: f64,
    pub estimated_usd: f64,
    pub pricing_matched: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceUsageBreakdown {
    pub workspace: String,
    pub tokens: u64,
    pub requests: u64,
    pub cache_hit_rate: f64,
    pub api_estimated_usd: f64,
    pub plan_equivalent_usd: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BotUsageBreakdown {
    pub bot_id: String,
    pub bot_name: String,
    pub tokens: u64,
    pub requests: u64,
    pub api_estimated_usd: f64,
    pub plan_equivalent_usd: f64,
}

/// Complete analytics report returned by `usage.report`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageReport {
    pub summary: UsageReportSummary,
    pub daily: Vec<DailyUsageRow>,
    pub by_provider: Vec<ProviderUsageBreakdown>,
    pub by_model: Vec<ModelUsageBreakdown>,
    pub by_workspace: Vec<WorkspaceUsageBreakdown>,
    pub by_bot: Vec<BotUsageBreakdown>,
    pub quotas: Vec<ProviderQuotaSnapshot>,
    pub providers: Vec<String>,
    pub models: Vec<String>,
    pub workspaces: Vec<String>,
    pub pricing_loaded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing_updated_at: Option<u64>,
}

/// Filters and local-calendar boundaries for `usage.report`.
#[derive(Clone, Debug, Default)]
pub struct UsageReportQuery {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub workspace: Option<String>,
    /// Inclusive lower bound for the selected range (`0` = all time).
    pub range_start_ms: u64,
    pub today_start_ms: u64,
    pub last_7_days_start_ms: u64,
    pub last_30_days_start_ms: u64,
}

/// Provider-returned request markers (what support and tracing ask for).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestLogIds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cf_ray: Option<String>,
}

/// One recorded API request (`api_usage` row) for the request log table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RequestLogRow {
    pub id: i64,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub background: bool,
    pub api_format: String,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    pub provider: String,
    pub model: String,
    pub billing_mode: ProviderBillingMode,
    pub finish: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub retry_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<i64>,
    pub ids: RequestLogIds,
    pub usage_reported: bool,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub reasoning_output_tokens: u64,
    #[serde(default)]
    pub used_tokens: u64,
    #[serde(default)]
    pub context_window: u64,
    #[serde(default)]
    pub cache_hit_rate: f64,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_usd: Option<f64>,
}

/// One page of the request log plus the filtered row count.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestLogPage {
    pub rows: Vec<RequestLogRow>,
    pub total: usize,
}

/// Filters and page window of the request log (newest first).
#[derive(Clone, Debug, Default)]
pub struct RequestLogQuery {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub workspace: Option<String>,
    pub session_id: Option<String>,
    pub source: Option<String>,
    pub status: Option<String>,
    pub search: Option<String>,
    pub range_start_ms: u64,
    pub page: usize,
    pub page_size: usize,
}

const MAX_LOG_PAGE_SIZE: usize = 500;

fn non_negative(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn cache_hit_rate(input: u64, cache_write: u64, cache_read: u64) -> f64 {
    let denom = input.saturating_add(cache_write).saturating_add(cache_read);
    if denom == 0 {
        0.0
    } else {
        (cache_read as f64 / denom as f64).clamp(0.0, 1.0)
    }
}

struct BillingResolver<'a> {
    by_key: HashMap<String, &'a ProviderBillingConfig>,
    pricing: &'a HashMap<String, ModelRegistryInfo>,
    pricing_lower: HashMap<String, ModelPricing>,
}

impl<'a> BillingResolver<'a> {
    fn new(
        providers: &'a [ProviderConfig],
        pricing: &'a HashMap<String, ModelRegistryInfo>,
    ) -> Self {
        let mut by_key = HashMap::new();
        for p in providers {
            by_key.insert(p.name.to_lowercase(), &p.billing);
            by_key.insert(p.id.to_lowercase(), &p.billing);
        }
        let mut pricing_lower = HashMap::new();
        for (key, info) in pricing {
            if let Some(cost) = info.pricing {
                pricing_lower.insert(key.to_lowercase(), cost);
            }
        }
        Self {
            by_key,
            pricing,
            pricing_lower,
        }
    }

    fn billing_for(&self, provider: &str) -> ProviderBillingConfig {
        self.by_key
            .get(&provider.to_lowercase())
            .copied()
            .cloned()
            .unwrap_or_default()
    }

    fn pricing_for(&self, model: &str) -> Option<ModelPricing> {
        let bare = model.rsplit('/').next().unwrap_or(model);
        if let Some(cost) = self.pricing.get(bare).and_then(|info| info.pricing) {
            return Some(cost);
        }
        let lower = bare.to_lowercase();
        if let Some(cost) = self.pricing_lower.get(&lower).copied() {
            return Some(cost);
        }
        // Strip common trailing date or variant suffixes (e.g. "-20250929", ":free")
        let stripped = lower.split(':').next().unwrap_or(&lower);
        self.pricing_lower.get(stripped).copied()
    }

    /// Returns `(billing_mode, billing_cfg, estimated_usd_if_priced)`.
    fn evaluate(
        &self,
        provider: &str,
        model: &str,
        input: u64,
        cache_read: u64,
        cache_write: u64,
        output: u64,
    ) -> (ProviderBillingConfig, Option<f64>) {
        let billing = self.billing_for(provider);
        match billing.mode {
            ProviderBillingMode::Free => (billing, Some(0.0)),
            ProviderBillingMode::Api => {
                let multiplier = billing
                    .rate_multiplier
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .unwrap_or(1.0);
                let usd = self
                    .pricing_for(model)
                    .and_then(|p| p.estimate_usd(input, cache_read, cache_write, output))
                    .map(|v| v * multiplier);
                (billing, usd)
            }
            ProviderBillingMode::Plan => {
                let usd = self
                    .pricing_for(model)
                    .and_then(|p| p.estimate_usd(input, cache_read, cache_write, output));
                (billing, usd)
            }
        }
    }
}

pub(crate) fn report(
    conn: &Connection,
    query: &UsageReportQuery,
    providers: &[ProviderConfig],
    pricing: &HashMap<String, ModelRegistryInfo>,
    pricing_updated_at: Option<u64>,
) -> Result<UsageReport, String> {
    let resolver = BillingResolver::new(providers, pricing);
    let provider_filter = query.provider.as_deref();
    let model_filter = query.model.as_deref();
    let workspace_filter = query.workspace.as_deref();

    // 1. All-time / 30d / 7d / today token headline totals (ignoring range_start_ms)
    let mut summary = conn
        .query_row(
            "SELECT
                COALESCE(SUM(a.input_tokens + a.cache_read_tokens + a.cache_write_tokens + a.output_tokens), 0),
                COALESCE(SUM(CASE WHEN a.started_at_ms >= ?4
                    THEN a.input_tokens + a.cache_read_tokens + a.cache_write_tokens + a.output_tokens ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN a.started_at_ms >= ?5
                    THEN a.input_tokens + a.cache_read_tokens + a.cache_write_tokens + a.output_tokens ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN a.started_at_ms >= ?6
                    THEN a.input_tokens + a.cache_read_tokens + a.cache_write_tokens + a.output_tokens ELSE 0 END), 0)
             FROM api_usage AS a
             LEFT JOIN sessions AS s ON s.id = a.session_id
             WHERE (?1 IS NULL OR a.provider = ?1)
               AND (?2 IS NULL OR a.model = ?2)
               AND (?3 IS NULL OR s.cwd = ?3)",
            params![
                provider_filter,
                model_filter,
                workspace_filter,
                query.last_30_days_start_ms,
                query.last_7_days_start_ms,
                query.today_start_ms,
            ],
            |row| {
                Ok(UsageReportSummary {
                    total_tokens: non_negative(row.get(0)?),
                    last_30_days_tokens: non_negative(row.get(1)?),
                    last_7_days_tokens: non_negative(row.get(2)?),
                    today_tokens: non_negative(row.get(3)?),
                    ..UsageReportSummary::default()
                })
            },
        )
        .map_err(|error| format!("Failed to query usage summary: {error}"))?;

    // 2. Range aggregate grouped by (day, provider, model, workspace, bot_id, bot_name)
    //    so all daily series, breakdowns, and cost/billing totals stay 100% consistent.
    let mut stmt = conn
        .prepare(
            "SELECT
                strftime('%Y-%m-%d', a.started_at_ms / 1000, 'unixepoch', 'localtime') AS day,
                a.provider,
                a.model,
                s.cwd,
                s.bot_id,
                b.name,
                COUNT(*),
                SUM(CASE WHEN a.finish = 'error' OR a.error IS NOT NULL THEN 1 ELSE 0 END),
                COALESCE(SUM(a.input_tokens), 0),
                COALESCE(SUM(a.cache_read_tokens), 0),
                COALESCE(SUM(a.cache_write_tokens), 0),
                COALESCE(SUM(a.output_tokens), 0),
                COALESCE(SUM(a.reasoning_output_tokens), 0),
                COALESCE(SUM(CASE WHEN a.ttft_ms IS NOT NULL THEN a.ttft_ms ELSE 0 END), 0),
                SUM(CASE WHEN a.ttft_ms IS NOT NULL THEN 1 ELSE 0 END)
             FROM api_usage AS a
             LEFT JOIN sessions AS s ON s.id = a.session_id
             LEFT JOIN bots AS b ON b.bot_id = s.bot_id
             WHERE (?1 IS NULL OR a.provider = ?1)
               AND (?2 IS NULL OR a.model = ?2)
               AND (?3 IS NULL OR s.cwd = ?3)
               AND a.started_at_ms >= ?4
             GROUP BY day, a.provider, a.model, s.cwd, s.bot_id, b.name",
        )
        .map_err(|error| format!("Failed to prepare usage breakdown query: {error}"))?;

    struct AggRow {
        day: String,
        provider: String,
        model: String,
        workspace: Option<String>,
        bot_id: Option<String>,
        bot_name: Option<String>,
        requests: u64,
        errors: u64,
        input: u64,
        cache_read: u64,
        cache_write: u64,
        output: u64,
        reasoning: u64,
        ttft_sum: u64,
        ttft_count: u64,
    }

    let rows = stmt
        .query_map(
            params![
                provider_filter,
                model_filter,
                workspace_filter,
                query.range_start_ms
            ],
            |row| {
                Ok(AggRow {
                    day: row.get::<_, String>(0)?,
                    provider: row.get::<_, String>(1)?,
                    model: row.get::<_, String>(2)?,
                    workspace: row.get::<_, Option<String>>(3)?,
                    bot_id: row.get::<_, Option<String>>(4)?,
                    bot_name: row.get::<_, Option<String>>(5)?,
                    requests: non_negative(row.get(6)?),
                    errors: non_negative(row.get(7)?),
                    input: non_negative(row.get(8)?),
                    cache_read: non_negative(row.get(9)?),
                    cache_write: non_negative(row.get(10)?),
                    output: non_negative(row.get(11)?),
                    reasoning: non_negative(row.get(12)?),
                    ttft_sum: non_negative(row.get(13)?),
                    ttft_count: non_negative(row.get(14)?),
                })
            },
        )
        .map_err(|error| format!("Failed to query usage breakdown: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read usage breakdown: {error}"))?;

    let mut daily_map: BTreeMap<String, DailyUsageRow> = BTreeMap::new();
    let mut provider_map: HashMap<String, ProviderUsageBreakdown> = HashMap::new();
    let mut model_map: HashMap<(String, String), ModelUsageBreakdown> = HashMap::new();
    let mut workspace_map: HashMap<String, (u64, u64, u64, u64, u64, f64, f64)> = HashMap::new();
    let mut bot_map: HashMap<String, BotUsageBreakdown> = HashMap::new();
    let mut ttft_sum_total: u64 = 0;
    let mut ttft_count_total: u64 = 0;

    for r in rows {
        let total_tokens = r
            .input
            .saturating_add(r.cache_read)
            .saturating_add(r.cache_write)
            .saturating_add(r.output);
        let (billing, usd_opt) = resolver.evaluate(
            &r.provider,
            &r.model,
            r.input,
            r.cache_read,
            r.cache_write,
            r.output,
        );
        let usd = usd_opt.unwrap_or(0.0);
        let pricing_matched = usd_opt.is_some();

        let (api_usd, plan_usd) = match billing.mode {
            ProviderBillingMode::Api => {
                summary.api_tokens = summary.api_tokens.saturating_add(total_tokens);
                summary.api_estimated_usd += usd;
                if !pricing_matched {
                    summary.unpriced_tokens = summary.unpriced_tokens.saturating_add(total_tokens);
                }
                (usd, 0.0)
            }
            ProviderBillingMode::Plan => {
                summary.plan_tokens = summary.plan_tokens.saturating_add(total_tokens);
                summary.plan_equivalent_usd += usd;
                if !pricing_matched {
                    summary.unpriced_tokens = summary.unpriced_tokens.saturating_add(total_tokens);
                }
                (0.0, usd)
            }
            ProviderBillingMode::Free => {
                summary.free_tokens = summary.free_tokens.saturating_add(total_tokens);
                (0.0, 0.0)
            }
        };

        summary.range_tokens = summary.range_tokens.saturating_add(total_tokens);
        summary.input_tokens = summary.input_tokens.saturating_add(r.input);
        summary.cache_read_tokens = summary.cache_read_tokens.saturating_add(r.cache_read);
        summary.cache_write_tokens = summary.cache_write_tokens.saturating_add(r.cache_write);
        summary.output_tokens = summary.output_tokens.saturating_add(r.output);
        summary.reasoning_tokens = summary.reasoning_tokens.saturating_add(r.reasoning);
        summary.request_count = summary.request_count.saturating_add(r.requests);
        summary.error_count = summary.error_count.saturating_add(r.errors);
        ttft_sum_total = ttft_sum_total.saturating_add(r.ttft_sum);
        ttft_count_total = ttft_count_total.saturating_add(r.ttft_count);

        let d = daily_map
            .entry(r.day.clone())
            .or_insert_with(|| DailyUsageRow {
                day: r.day.clone(),
                ..DailyUsageRow::default()
            });
        d.input_tokens = d.input_tokens.saturating_add(r.input);
        d.cache_read_tokens = d.cache_read_tokens.saturating_add(r.cache_read);
        d.cache_write_tokens = d.cache_write_tokens.saturating_add(r.cache_write);
        d.output_tokens = d.output_tokens.saturating_add(r.output);
        d.total_tokens = d.total_tokens.saturating_add(total_tokens);
        d.requests = d.requests.saturating_add(r.requests);
        d.api_estimated_usd += api_usd;
        d.plan_equivalent_usd += plan_usd;

        let p = provider_map
            .entry(r.provider.clone())
            .or_insert_with(|| ProviderUsageBreakdown {
                provider: r.provider.clone(),
                billing_mode: billing.mode,
                plan_name: billing.plan_name.clone(),
                monthly_fee: billing.monthly_fee,
                currency: billing.currency.clone(),
                pricing_matched: true,
                ..ProviderUsageBreakdown::default()
            });
        p.tokens = p.tokens.saturating_add(total_tokens);
        p.input_tokens = p.input_tokens.saturating_add(r.input);
        p.cache_read_tokens = p.cache_read_tokens.saturating_add(r.cache_read);
        p.cache_write_tokens = p.cache_write_tokens.saturating_add(r.cache_write);
        p.output_tokens = p.output_tokens.saturating_add(r.output);
        p.requests = p.requests.saturating_add(r.requests);
        p.estimated_usd += usd;
        if !pricing_matched {
            p.pricing_matched = false;
        }

        let m = model_map
            .entry((r.provider.clone(), r.model.clone()))
            .or_insert_with(|| ModelUsageBreakdown {
                provider: r.provider.clone(),
                model: r.model.clone(),
                billing_mode: billing.mode,
                pricing_matched,
                ..ModelUsageBreakdown::default()
            });
        m.tokens = m.tokens.saturating_add(total_tokens);
        m.input_tokens = m.input_tokens.saturating_add(r.input);
        m.cache_read_tokens = m.cache_read_tokens.saturating_add(r.cache_read);
        m.cache_write_tokens = m.cache_write_tokens.saturating_add(r.cache_write);
        m.output_tokens = m.output_tokens.saturating_add(r.output);
        m.requests = m.requests.saturating_add(r.requests);
        m.estimated_usd += usd;
        if !pricing_matched {
            m.pricing_matched = false;
        }

        if let Some(ws) = r.workspace.filter(|w| !w.trim().is_empty()) {
            let entry = workspace_map
                .entry(ws)
                .or_insert((0, 0, 0, 0, 0, 0.0, 0.0));
            entry.0 = entry.0.saturating_add(total_tokens);
            entry.1 = entry.1.saturating_add(r.requests);
            entry.2 = entry.2.saturating_add(r.input);
            entry.3 = entry.3.saturating_add(r.cache_write);
            entry.4 = entry.4.saturating_add(r.cache_read);
            entry.5 += api_usd;
            entry.6 += plan_usd;
        }

        if let Some(bot_id) = r.bot_id.filter(|b| !b.trim().is_empty()) {
            let b = bot_map
                .entry(bot_id.clone())
                .or_insert_with(|| BotUsageBreakdown {
                    bot_name: r.bot_name.clone().unwrap_or_else(|| bot_id.clone()),
                    bot_id,
                    ..BotUsageBreakdown::default()
                });
            b.tokens = b.tokens.saturating_add(total_tokens);
            b.requests = b.requests.saturating_add(r.requests);
            b.api_estimated_usd += api_usd;
            b.plan_equivalent_usd += plan_usd;
        }
    }

    summary.cache_hit_rate = cache_hit_rate(
        summary.input_tokens,
        summary.cache_write_tokens,
        summary.cache_read_tokens,
    );
    summary.avg_ttft_ms = (ttft_count_total > 0).then_some(ttft_sum_total / ttft_count_total);

    let mut by_provider: Vec<ProviderUsageBreakdown> = provider_map
        .into_values()
        .map(|mut p| {
            p.cache_hit_rate = cache_hit_rate(p.input_tokens, p.cache_write_tokens, p.cache_read_tokens);
            p
        })
        .collect();
    by_provider.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.provider.cmp(&b.provider)));

    let mut by_model: Vec<ModelUsageBreakdown> = model_map
        .into_values()
        .map(|mut m| {
            m.cache_hit_rate = cache_hit_rate(m.input_tokens, m.cache_write_tokens, m.cache_read_tokens);
            m
        })
        .collect();
    by_model.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.model.cmp(&b.model)));

    let mut by_workspace: Vec<WorkspaceUsageBreakdown> = workspace_map
        .into_iter()
        .map(|(workspace, (tokens, requests, inp, cw, cr, api_usd, plan_usd))| {
            WorkspaceUsageBreakdown {
                workspace,
                tokens,
                requests,
                cache_hit_rate: cache_hit_rate(inp, cw, cr),
                api_estimated_usd: api_usd,
                plan_equivalent_usd: plan_usd,
            }
        })
        .collect();
    by_workspace.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.workspace.cmp(&b.workspace)));

    let mut by_bot: Vec<BotUsageBreakdown> = bot_map.into_values().collect();
    by_bot.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.bot_name.cmp(&b.bot_name)));

    // 3. Unfiltered filter options
    let mut options_stmt = conn
        .prepare(
            "SELECT DISTINCT provider, model
             FROM api_usage
             ORDER BY provider COLLATE NOCASE, model COLLATE NOCASE",
        )
        .map_err(|error| format!("Failed to prepare usage options query: {error}"))?;
    let option_rows = options_stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| format!("Failed to query usage options: {error}"))?;
    let mut provider_opts = BTreeSet::new();
    let mut model_opts = BTreeSet::new();
    for row in option_rows {
        let (p, m) = row.map_err(|error| format!("Failed to read usage options: {error}"))?;
        provider_opts.insert(p);
        model_opts.insert(m);
    }

    let mut workspaces_stmt = conn
        .prepare(
            "SELECT DISTINCT s.cwd
             FROM api_usage AS a
             INNER JOIN sessions AS s ON s.id = a.session_id
             WHERE s.cwd IS NOT NULL AND TRIM(s.cwd) != ''
             ORDER BY s.cwd COLLATE NOCASE",
        )
        .map_err(|error| format!("Failed to prepare usage workspace query: {error}"))?;
    let workspace_opts = workspaces_stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| format!("Failed to query usage workspaces: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read usage workspaces: {error}"))?;

    // 4. Live quota snapshots (from HTTP headers or future vendor quota plugins)
    let mut quota_stmt = conn
        .prepare(
            "SELECT provider, source, plan_name, windows_json, balance_text, updated_at_ms
             FROM provider_quota_snapshots
             ORDER BY updated_at_ms DESC",
        )
        .map_err(|error| format!("Failed to prepare quota snapshots query: {error}"))?;
    let quotas = quota_stmt
        .query_map([], |row| {
            let provider: String = row.get(0)?;
            let source: String = row.get(1)?;
            let plan_name: Option<String> = row.get(2)?;
            let windows_json: String = row.get(3)?;
            let balance_text: Option<String> = row.get(4)?;
            let updated_at_ms = non_negative(row.get(5)?);
            let windows: Vec<QuotaWindowSnapshot> =
                serde_json::from_str(&windows_json).unwrap_or_default();
            let resolved_plan = plan_name.or_else(|| resolver.billing_for(&provider).plan_name);
            Ok(ProviderQuotaSnapshot {
                provider,
                source,
                plan_name: resolved_plan,
                windows,
                balance_text,
                updated_at_ms,
            })
        })
        .map_err(|error| format!("Failed to query quota snapshots: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read quota snapshots: {error}"))?;

    Ok(UsageReport {
        summary,
        daily: daily_map.into_values().collect(),
        by_provider,
        by_model,
        by_workspace,
        by_bot,
        quotas,
        providers: provider_opts.into_iter().collect(),
        models: model_opts.into_iter().collect(),
        workspaces: workspace_opts,
        pricing_loaded: !pricing.is_empty(),
        pricing_updated_at,
    })
}

const LOG_FILTER: &str = "
    WHERE (?1 IS NULL OR a.provider = ?1)
      AND (?2 IS NULL OR a.model = ?2)
      AND (?3 IS NULL OR s.cwd = ?3)
      AND a.started_at_ms >= ?4
      AND (?5 IS NULL OR a.session_id = ?5)
      AND (?6 IS NULL OR a.source = ?6)
      AND (
          ?7 IS NULL
          OR (?7 = 'error' AND (a.finish = 'error' OR (a.error IS NOT NULL AND a.error != '')))
          OR (?7 = 'ok' AND a.finish != 'error' AND (a.error IS NULL OR a.error = ''))
      )
      AND (
          ?8 IS NULL
          OR INSTR(LOWER(a.session_id), LOWER(?8)) > 0
          OR INSTR(LOWER(COALESCE(s.title, '')), LOWER(?8)) > 0
          OR INSTR(LOWER(COALESCE(a.request_id, '')), LOWER(?8)) > 0
          OR INSTR(LOWER(COALESCE(a.trace_id, '')), LOWER(?8)) > 0
          OR INSTR(LOWER(COALESCE(a.response_id, '')), LOWER(?8)) > 0
          OR INSTR(LOWER(COALESCE(a.cf_ray, '')), LOWER(?8)) > 0
          OR INSTR(LOWER(COALESCE(a.error, '')), LOWER(?8)) > 0
          OR INSTR(LOWER(a.provider), LOWER(?8)) > 0
          OR INSTR(LOWER(a.model), LOWER(?8)) > 0
      )";

pub(crate) fn request_log(
    conn: &Connection,
    query: &RequestLogQuery,
    providers: &[ProviderConfig],
    pricing: &HashMap<String, ModelRegistryInfo>,
) -> Result<RequestLogPage, String> {
    let resolver = BillingResolver::new(providers, pricing);
    let provider = query.provider.as_deref();
    let model = query.model.as_deref();
    let workspace = query.workspace.as_deref();
    let session_id = query.session_id.as_deref();
    let source = query.source.as_deref();
    let status = query.status.as_deref().filter(|s| matches!(*s, "ok" | "error"));
    let search = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let page_size = query.page_size.clamp(1, MAX_LOG_PAGE_SIZE);
    let offset = query.page.saturating_mul(page_size);
    let page_size = i64::try_from(page_size).unwrap_or(MAX_LOG_PAGE_SIZE as i64);
    let offset = i64::try_from(offset).unwrap_or(i64::MAX);

    let total_sql = format!(
        "SELECT COUNT(*)
         FROM api_usage AS a
         LEFT JOIN sessions AS s ON s.id = a.session_id
         {LOG_FILTER}"
    );
    let total: i64 = conn
        .query_row(
            &total_sql,
            params![
                provider,
                model,
                workspace,
                query.range_start_ms,
                session_id,
                source,
                status,
                search
            ],
            |row| row.get(0),
        )
        .map_err(|error| format!("Failed to count request log: {error}"))?;

    let rows_sql = format!(
        "SELECT
             a.id,
             a.session_id,
             s.title,
             a.source,
             a.turn_id,
             a.step,
             a.agent_id,
             a.background,
             a.api_format,
             a.started_at_ms,
             s.cwd,
             a.provider,
             a.model,
             a.finish,
             a.error,
             a.retry_count,
             a.http_status,
             a.request_id,
             a.trace_id,
             a.response_id,
             a.cf_ray,
             a.usage_reported,
             a.input_tokens,
             a.cache_read_tokens,
             a.cache_write_tokens,
             a.output_tokens,
             a.reasoning_output_tokens,
             a.used_tokens,
             a.context_window,
             a.duration_ms,
             a.ttft_ms
         FROM api_usage AS a
         LEFT JOIN sessions AS s ON s.id = a.session_id
         {LOG_FILTER}
         ORDER BY a.started_at_ms DESC, a.id DESC
         LIMIT ?9 OFFSET ?10"
    );
    let mut stmt = conn
        .prepare(&rows_sql)
        .map_err(|error| format!("Failed to prepare request log query: {error}"))?;
    let rows = stmt
        .query_map(
            params![
                provider,
                model,
                workspace,
                query.range_start_ms,
                session_id,
                source,
                status,
                search,
                page_size,
                offset
            ],
            |row| {
                let provider_name: String = row.get(11)?;
                let model_id: String = row.get(12)?;
                let input_tokens = non_negative(row.get::<_, i64>(22)?);
                let cache_read_tokens = non_negative(row.get::<_, i64>(23)?);
                let cache_write_tokens = non_negative(row.get::<_, i64>(24)?);
                let output_tokens = non_negative(row.get::<_, i64>(25)?);
                let (billing, estimated_usd) = resolver.evaluate(
                    &provider_name,
                    &model_id,
                    input_tokens,
                    cache_read_tokens,
                    cache_write_tokens,
                    output_tokens,
                );
                Ok(RequestLogRow {
                    id: row.get::<_, i64>(0)?,
                    session_id: row.get::<_, String>(1)?,
                    session_title: row.get::<_, Option<String>>(2)?,
                    source: row.get::<_, String>(3)?,
                    turn_id: row.get::<_, Option<String>>(4)?,
                    step: row.get::<_, Option<i64>>(5)?.and_then(|v| u32::try_from(v).ok()),
                    agent_id: row.get::<_, Option<String>>(6)?,
                    background: row.get::<_, bool>(7)?,
                    api_format: row.get::<_, String>(8)?,
                    started_at_ms: non_negative(row.get::<_, i64>(9)?),
                    workspace: row.get::<_, Option<String>>(10)?,
                    provider: provider_name,
                    model: model_id,
                    billing_mode: billing.mode,
                    finish: row.get::<_, String>(13)?,
                    error: row.get::<_, Option<String>>(14)?,
                    retry_count: u32::try_from(row.get::<_, i64>(15)?).unwrap_or(0),
                    http_status: row.get::<_, Option<i64>>(16)?,
                    ids: RequestLogIds {
                        request_id: row.get::<_, Option<String>>(17)?,
                        trace_id: row.get::<_, Option<String>>(18)?,
                        response_id: row.get::<_, Option<String>>(19)?,
                        cf_ray: row.get::<_, Option<String>>(20)?,
                    },
                    usage_reported: row.get::<_, bool>(21)?,
                    input_tokens,
                    cache_read_tokens,
                    cache_write_tokens,
                    output_tokens,
                    reasoning_output_tokens: non_negative(row.get::<_, i64>(26)?),
                    used_tokens: non_negative(row.get::<_, i64>(27)?),
                    context_window: non_negative(row.get::<_, i64>(28)?),
                    cache_hit_rate: cache_hit_rate(
                        input_tokens,
                        cache_write_tokens,
                        cache_read_tokens,
                    ),
                    duration_ms: non_negative(row.get::<_, i64>(29)?),
                    ttft_ms: row.get::<_, Option<i64>>(30)?.map(non_negative),
                    estimated_usd,
                })
            },
        )
        .map_err(|error| format!("Failed to query request log: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read request log: {error}"))?;

    Ok(RequestLogPage {
        rows,
        total: usize::try_from(total).unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use pig_protocol::{ApiFormat, ModelConfig};
    use pig_provider::{ProviderRateLimit, ProviderResponseMetadata, ProviderUsage};

    use super::*;
    use crate::api_usage::ApiUsageRecord;
    use crate::store::Store;

    fn open_test_store(name: &str) -> (PathBuf, Store) {
        let dir = std::env::temp_dir().join(format!(
            "pig-usage-test-{}-{}-{name}",
            std::process::id(),
            crate::model_io::now_ms()
        ));
        let store = Store::open(&dir).expect("open store");
        (dir, store)
    }

    fn make_provider(name: &str, billing: ProviderBillingConfig) -> ProviderConfig {
        ProviderConfig {
            id: name.to_lowercase().replace(' ', "-"),
            name: name.to_string(),
            base_url: "https://example.com".to_string(),
            requires_api_key: true,
            api_format: ApiFormat::AnthropicMessages,
            enabled: true,
            models: vec![ModelConfig::new("claude-sonnet-4-5", 200_000, 8_192)],
            icon: None,
            key_url: None,
            billing,
        }
    }

    fn test_pricing() -> HashMap<String, ModelRegistryInfo> {
        let mut map = HashMap::new();
        map.insert(
            "claude-sonnet-4-5".to_string(),
            ModelRegistryInfo {
                full_id: "anthropic/claude-sonnet-4-5".to_string(),
                pricing: Some(ModelPricing {
                    input: Some(3.0),
                    output: Some(15.0),
                    cache_read: Some(0.3),
                    cache_write: Some(3.75),
                }),
                ..ModelRegistryInfo::default()
            },
        );
        map
    }

    #[test]
    fn report_separates_api_plan_and_free_billing_and_records_rate_limit_snapshots() {
        let (dir, store) = open_test_store("billing-separation");

        // 1. Pay-as-you-go API call (0.5x proxy discount)
        let mut api_rec = ApiUsageRecord {
            session_id: "s-api".to_string(),
            source: "main".to_string(),
            provider: "OpenRouter".to_string(),
            model: "anthropic/claude-sonnet-4-5".to_string(),
            api_format: "OpenAiChat".to_string(),
            started_at_ms: 1_700_000_000_000,
            duration_ms: 500,
            ttft_ms: Some(120),
            finish: "stop".to_string(),
            ..Default::default()
        };
        api_rec.set_usage(Some(ProviderUsage {
            input: 1_000_000,
            cache_read: 0,
            cache_write: 0,
            output: 1_000_000,
            used: 2_000_000,
            total: 200_000,
            reasoning_output: 0,
        }));
        store.record_api_usage(&api_rec);

        // 2. Coding Plan call with cache_write + cache_read + HTTP rate-limit headers
        let mut plan_rec = ApiUsageRecord {
            session_id: "s-plan".to_string(),
            source: "main".to_string(),
            provider: "BigModel Coding Plan".to_string(),
            model: "claude-sonnet-4-5".to_string(),
            api_format: "AnthropicMessages".to_string(),
            started_at_ms: 1_700_000_010_000,
            duration_ms: 800,
            ttft_ms: Some(200),
            finish: "stop".to_string(),
            response: ProviderResponseMetadata {
                http_status: Some(200),
                rate_limit: Some(ProviderRateLimit {
                    requests_limit: Some(100),
                    requests_remaining: Some(25),
                    requests_reset: Some("2026-12-22T15:00:00Z".to_string()),
                    tokens_limit: None,
                    tokens_remaining: None,
                    tokens_reset: None,
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        plan_rec.set_usage(Some(ProviderUsage {
            input: 100_000,
            cache_read: 900_000,
            cache_write: 100_000,
            output: 100_000,
            used: 1_200_000,
            total: 200_000,
            reasoning_output: 0,
        }));
        store.record_api_usage(&plan_rec);

        // 3. Free / Local model call
        let mut free_rec = ApiUsageRecord {
            session_id: "s-local".to_string(),
            source: "main".to_string(),
            provider: "Ollama Local".to_string(),
            model: "qwen3-coder".to_string(),
            api_format: "OpenAiChat".to_string(),
            started_at_ms: 1_700_000_020_000,
            duration_ms: 300,
            finish: "stop".to_string(),
            ..Default::default()
        };
        free_rec.set_usage(Some(ProviderUsage {
            input: 500_000,
            cache_read: 0,
            cache_write: 0,
            output: 500_000,
            used: 1_000_000,
            total: 128_000,
            reasoning_output: 0,
        }));
        store.record_api_usage(&free_rec);

        let providers = vec![
            make_provider(
                "OpenRouter",
                ProviderBillingConfig {
                    mode: ProviderBillingMode::Api,
                    rate_multiplier: Some(0.5),
                    ..Default::default()
                },
            ),
            make_provider(
                "BigModel Coding Plan",
                ProviderBillingConfig {
                    mode: ProviderBillingMode::Plan,
                    plan_name: Some("GLM Pro".to_string()),
                    monthly_fee: Some(40.0),
                    currency: Some("CNY".to_string()),
                    rate_multiplier: None,
                },
            ),
            make_provider(
                "Ollama Local",
                ProviderBillingConfig {
                    mode: ProviderBillingMode::Free,
                    ..Default::default()
                },
            ),
        ];

        let report = store
            .usage_report(
                &UsageReportQuery {
                    range_start_ms: 0,
                    today_start_ms: 1_700_000_000_000,
                    last_7_days_start_ms: 1_700_000_000_000,
                    last_30_days_start_ms: 1_700_000_000_000,
                    ..Default::default()
                },
                &providers,
                &test_pricing(),
                Some(12345),
            )
            .expect("usage report");

        // API spend: (1M*$3 + 1M*$15) * 0.5 = $9.00 — strictly OpenRouter only!
        assert!((report.summary.api_estimated_usd - 9.0).abs() < 1e-6);
        // Plan equiv: 0.1M*$3 + 0.9M*$0.3 + 0.1M*$3.75 + 0.1M*$15 = $0.30 + $0.27 + $0.375 + $1.50 = $2.445
        assert!((report.summary.plan_equivalent_usd - 2.445).abs() < 1e-6);
        assert_eq!(report.summary.api_tokens, 2_000_000);
        assert_eq!(report.summary.plan_tokens, 1_200_000);
        assert_eq!(report.summary.free_tokens, 1_000_000);
        assert_eq!(report.summary.cache_write_tokens, 100_000);
        assert_eq!(report.summary.avg_ttft_ms, Some(160));
        assert_eq!(report.quotas.len(), 1);
        assert_eq!(report.quotas[0].provider, "BigModel Coding Plan");
        assert_eq!(report.quotas[0].plan_name.as_deref(), Some("GLM Pro"));
        assert!((report.quotas[0].windows[0].used_percent - 75.0).abs() < 1e-6);

        let log = store
            .request_log(
                &RequestLogQuery {
                    provider: None,
                    model: None,
                    workspace: None,
                    session_id: None,
                    source: None,
                    status: None,
                    search: None,
                    range_start_ms: 0,
                    page: 0,
                    page_size: 2,
                },
                &providers,
                &test_pricing(),
            )
            .expect("request log");
        assert_eq!(log.total, 3);
        assert_eq!(log.rows.len(), 2);
        assert_eq!(log.rows[0].provider, "Ollama Local");
        assert_eq!(log.rows[0].session_id, "s-local");
        assert_eq!(log.rows[0].source, "main");
        assert_eq!(log.rows[0].billing_mode, ProviderBillingMode::Free);
        assert_eq!(log.rows[1].provider, "BigModel Coding Plan");
        assert_eq!(log.rows[1].cache_write_tokens, 100_000);

        // Verify session_id, source, status, and search filters.
        let mut err_rec = ApiUsageRecord {
            session_id: "s-api".to_string(),
            source: "guardian".to_string(),
            provider: "OpenRouter".to_string(),
            model: "claude-sonnet-4-6".to_string(),
            api_format: "AnthropicMessages".to_string(),
            started_at_ms: 1_700_000_030_000,
            duration_ms: 90,
            finish: "error".to_string(),
            error: Some("rate limit 429".to_string()),
            retry_count: 2,
            ..Default::default()
        };
        err_rec.response.http_status = Some(429);
        err_rec.response.request_id = Some("req-guardian-429".to_string());
        store.record_api_usage(&err_rec);

        let guardian_err = store
            .request_log(
                &RequestLogQuery {
                    session_id: Some("s-api".to_string()),
                    source: Some("guardian".to_string()),
                    status: Some("error".to_string()),
                    search: Some("req-guardian".to_string()),
                    range_start_ms: 0,
                    page: 0,
                    page_size: 20,
                    ..Default::default()
                },
                &providers,
                &test_pricing(),
            )
            .expect("filtered request log");
        assert_eq!(guardian_err.total, 1);
        assert_eq!(guardian_err.rows[0].source, "guardian");
        assert_eq!(guardian_err.rows[0].http_status, Some(429));
        assert_eq!(guardian_err.rows[0].retry_count, 2);
        assert_eq!(
            guardian_err.rows[0].ids.request_id.as_deref(),
            Some("req-guardian-429")
        );

        let ok_only = store
            .request_log(
                &RequestLogQuery {
                    status: Some("ok".to_string()),
                    range_start_ms: 0,
                    page: 0,
                    page_size: 20,
                    ..Default::default()
                },
                &providers,
                &test_pricing(),
            )
            .expect("ok request log");
        assert_eq!(ok_only.total, 3);

        let _ = std::fs::remove_dir_all(dir);
    }
}
