import fs from "fs/promises";
import { Clipboard, computed, effect, Scroll, signal, Text, token, View } from "nsh";
import { Button, Input, Select } from "nsh/base";
import { Bar, Grid, Plot, PlotAxis } from "nsh/base/plot";
import { FileDialog } from "nsh/desktop";
import { t } from "../../i18n";
import type {
  DailyUsageRow,
  ProviderBillingMode,
  ProviderQuotaSnapshot,
  ProviderUsageBreakdown,
  UsageRequestLogRow,
} from "../../protocol";
import type { UiContext } from "../../ui-context";
import { Icon } from "../icon";
import { Segmented } from "../segmented";

type RangePreset = "7d" | "30d" | "90d" | "all";
type ChartMetric = "tokens" | "cost";
export type UsageBreakdownTab = "providers" | "models" | "workspaces" | "bots" | "logs";
type LogStatusFilter = "__all__" | "ok" | "error";

const ALL_FILTER = "__all__";
const LOG_PAGE_SIZE = 20;
const LOG_EXPORT_LIMIT = 500;

function formatSourceLabel(source?: string | null): string {
  switch (source) {
    case "main":
      return t("settings.usage.log.source_main");
    case "subagent":
      return t("settings.usage.log.source_subagent");
    case "guardian":
      return t("settings.usage.log.source_guardian");
    case "compact":
      return t("settings.usage.log.source_compact");
    case "title":
      return t("settings.usage.log.source_title");
    case "plugin":
      return t("settings.usage.log.source_plugin");
    default:
      return source || t("settings.usage.log.source_main");
  }
}

function csvCell(value: unknown): string {
  const str = value == null ? "" : String(value);
  if (str.includes(",") || str.includes("\"") || str.includes("\n") || str.includes("\r")) {
    return `"${str.replace(/"/g, "\"\"")}"`;
  }
  return str;
}

function requestLogsToCsv(rows: UsageRequestLogRow[]): string {
  const headers = [
    "id",
    "started_at",
    "session_id",
    "session_title",
    "source",
    "provider",
    "model",
    "billing_mode",
    "api_format",
    "finish",
    "http_status",
    "retry_count",
    "duration_ms",
    "ttft_ms",
    "input_tokens",
    "cache_read_tokens",
    "cache_write_tokens",
    "output_tokens",
    "reasoning_output_tokens",
    "cache_hit_rate",
    "used_tokens",
    "context_window",
    "estimated_usd",
    "request_id",
    "trace_id",
    "response_id",
    "cf_ray",
    "workspace",
    "error",
  ];
  const lines = [headers.join(",")];
  for (const row of rows) {
    lines.push(
      [
        row.id ?? "",
        new Date(row.started_at_ms).toISOString(),
        row.session_id ?? "",
        row.session_title ?? "",
        row.source ?? "",
        row.provider,
        row.model,
        row.billing_mode,
        row.api_format ?? "",
        row.finish,
        row.http_status ?? "",
        row.retry_count ?? 0,
        row.duration_ms,
        row.ttft_ms ?? "",
        row.input_tokens,
        row.cache_read_tokens,
        row.cache_write_tokens,
        row.output_tokens,
        row.reasoning_output_tokens ?? 0,
        row.cache_hit_rate != null ? row.cache_hit_rate.toFixed(4) : "",
        row.used_tokens ?? 0,
        row.context_window ?? 0,
        row.estimated_usd != null ? row.estimated_usd.toFixed(6) : "",
        row.ids.request_id ?? "",
        row.ids.trace_id ?? "",
        row.ids.response_id ?? "",
        row.ids.cf_ray ?? "",
        row.workspace ?? "",
        row.error ?? "",
      ]
        .map(csvCell)
        .join(","),
    );
  }
  return lines.join("\n");
}

function formatTokens(value: number): string {
  if (value >= 1_000_000_000) return `${(value / 1_000_000_000).toFixed(2)}B`;
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(2)}M`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(1)}K`;
  return String(Math.round(value));
}

function formatUsd(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "$0.00";
  if (value < 0.01) return `$${value.toFixed(4)}`;
  if (value < 10) return `$${value.toFixed(3)}`;
  return `$${value.toFixed(2)}`;
}

function formatPercent(rate: number): string {
  if (!Number.isFinite(rate) || rate <= 0) return "0%";
  return `${Math.round(rate * 1000) / 10}%`;
}

function formatDurationMs(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms)) return "—";
  if (ms >= 1000) return `${(ms / 1000).toFixed(1)}s`;
  return `${Math.round(ms)}ms`;
}

function formatTimestamp(ms: number): string {
  const date = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

function rangeStartMs(preset: RangePreset): number {
  if (preset === "all") return 0;
  const now = new Date();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const days = preset === "7d" ? 6 : preset === "30d" ? 29 : 89;
  return Math.max(0, startOfToday - days * 86_400_000);
}

function billingBadgeMeta(mode: ProviderBillingMode): {
  label: string;
  bgClass: string;
  textStyle?: { color: string };
} {
  switch (mode) {
    case "plan":
      return {
        label: t("settings.usage.billing_badge.plan"),
        bgClass: "bg-primary/15",
        textStyle: { color: token("primary") },
      };
    case "free":
      return {
        label: t("settings.usage.billing_badge.free"),
        bgClass: "bg-muted",
      };
    default:
      return {
        label: t("settings.usage.billing_badge.api"),
        bgClass: "bg-muted",
      };
  }
}

function BillingBadge(props: { mode: ProviderBillingMode }) {
  const meta = () => billingBadgeMeta(props.mode);
  return (
    <View class={`shrink-0 rounded px-1.5 py-0.5 ${meta().bgClass}`}>
      <Text
        class="text-[10px] font-medium text-muted-foreground"
        style={meta().textStyle}
      >
        {meta().label}
      </Text>
    </View>
  );
}

function LegendDot(props: { color: string; label: string; value?: string }) {
  return (
    <View class="flex-row items-center gap-1.5">
      <View class="h-2 w-2 rounded-full" style={{ backgroundColor: props.color }} />
      <Text class="text-[11px] text-muted-foreground">{props.label}</Text>
      <If when={props.value !== undefined}>
        <Text class="font-mono text-[11px] text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
          {props.value}
        </Text>
      </If>
    </View>
  );
}

function KpiCard(props: {
  testID: string;
  title: string;
  value: string;
  subtitle: string;
  accentColor?: string;
  extra?: string;
}) {
  return (
    <View testID={props.testID} class="min-w-0 flex-1 gap-1 rounded-xl border border-border bg-card p-3.5">
      <Text class="text-xs text-muted-foreground">{props.title}</Text>
      <Text
        class="text-xl font-semibold text-foreground"
        style={{
          fontVariant: ["tabular-nums"],
          ...(props.accentColor ? { color: props.accentColor } : {}),
        }}
      >
        {props.value}
      </Text>
      <Text style={{ numberOfLines: 1 }} class="text-[11px] text-muted-foreground">
        {props.subtitle}
      </Text>
      <If when={Boolean(props.extra)}>
        <Text style={{ numberOfLines: 1 }} class="text-[10px] text-muted-foreground">
          {props.extra}
        </Text>
      </If>
    </View>
  );
}

function PlanQuotaStrip(props: {
  planProviders: ProviderUsageBreakdown[];
  quotas: ProviderQuotaSnapshot[];
  canRefreshQuotas: boolean;
  refreshing: boolean;
  onRefreshQuotas: () => void;
}) {
  const sourceLabel = (source: string) =>
    source === "http_headers"
      ? t("settings.usage.quota.source_headers")
      : source.startsWith("plugin:")
        ? t("settings.usage.quota.source_plugin")
        : source;

  return (
    <View testID="usage-quota-strip" class="gap-2.5 rounded-xl border border-border bg-card p-4">
      <View class="flex-row items-center justify-between gap-2">
        <View class="flex-row items-center gap-2">
          <Icon name="layers" size={14} color={token("primary")} />
          <Text class="text-sm font-medium text-foreground">{t("settings.usage.quota.title")}</Text>
        </View>
        <If when={props.canRefreshQuotas}>
          <Button
            testID="usage-refresh-quotas"
            disabled={props.refreshing}
            class="flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-background/70 px-2.5 py-1 hover:bg-accent disabled:opacity-50"
            onPress={props.onRefreshQuotas}
          >
            <Icon
              name="refresh-cw"
              size={12}
              class={props.refreshing ? "animate-spin" : undefined}
              color={token("foreground")}
            />
            <Text class="text-xs text-foreground">
              {props.refreshing
                ? t("settings.usage.quota.refreshing")
                : t("settings.usage.quota.refresh_btn")}
            </Text>
          </Button>
        </If>
      </View>
      <If when={props.planProviders.length === 0 && props.quotas.length === 0}>
        <Text class="text-xs text-muted-foreground">{t("settings.usage.quota.empty_hint")}</Text>
      </If>
      <View class="flex-row flex-wrap gap-3">
        <Each of={props.planProviders} key={(item) => item.provider}>
          {(item) => {
            const label = () => item().plan_name || item().provider;
            const feeText = () =>
              item().monthly_fee != null
                ? t("settings.usage.quota.monthly_fee", {
                    currency: item().currency || "CNY",
                    fee: item().monthly_fee!,
                  })
                : null;
            return (
              <View class="min-w-56 flex-1 gap-1.5 rounded-lg border border-border/70 bg-background/60 p-3">
                <View class="flex-row items-center gap-2">
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-semibold text-foreground">
                    {label()}
                  </Text>
                  <BillingBadge mode="plan" />
                </View>
                <View class="flex-row items-baseline gap-2">
                  <Text class="font-mono text-sm font-semibold text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                    {formatTokens(item().tokens)}
                  </Text>
                  <If when={item().pricing_matched && item().estimated_usd > 0}>
                    <Text class="font-mono text-xs" style={{ color: token("primary"), fontVariant: ["tabular-nums"] }}>
                      {t("settings.usage.quota.equiv_ratio", { usd: formatUsd(item().estimated_usd) })}
                    </Text>
                  </If>
                </View>
                <View class="flex-row items-center gap-2">
                  <If when={Boolean(feeText())}>
                    <Text class="text-[11px] text-muted-foreground">{feeText()}</Text>
                  </If>
                  <Text class="text-[11px] text-muted-foreground">
                    {t("settings.usage.table.calls", { count: item().requests })}
                  </Text>
                </View>
              </View>
            );
          }}
        </Each>
        <Each of={props.quotas} key={(q) => q.provider}>
          {(quota) => (
            <View class="min-w-60 flex-1 gap-2 rounded-lg border border-border/70 bg-background/60 p-3">
              <View class="flex-row items-center justify-between gap-2">
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-semibold text-foreground">
                  {quota().plan_name || quota().provider}
                </Text>
                <Text class="text-[10px] text-muted-foreground">
                  {sourceLabel(quota().source)}
                </Text>
              </View>
              <If when={Boolean(quota().balance_text)}>
                <Text class="font-mono text-xs text-foreground">{quota().balance_text}</Text>
              </If>
              <Each of={quota().windows} key={(w) => w.label}>
                {(win) => {
                  const pct = () => Math.max(0, Math.min(100, Math.round(win().used_percent)));
                  const title = () =>
                    win().label === "requests"
                      ? t("settings.usage.quota.window_requests")
                      : win().label === "tokens"
                        ? t("settings.usage.quota.window_tokens")
                        : win().label;
                  return (
                    <View class="gap-1">
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="text-[11px] text-muted-foreground">{title()}</Text>
                        <Text class="font-mono text-[11px] text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {win().remaining != null && win().limit != null
                            ? t("settings.usage.quota.remaining", {
                                remaining: formatTokens(win().remaining!),
                                limit: formatTokens(win().limit!),
                              })
                            : `${pct()}%`}
                        </Text>
                      </View>
                      <View class="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                        <View
                          class="h-full rounded-full"
                          style={{
                            width: `${pct()}%`,
                            backgroundColor: pct() >= 85 ? token("warning") : token("primary"),
                          }}
                        />
                      </View>
                      <If when={Boolean(win().reset_at)}>
                        <Text class="text-[10px] text-muted-foreground">
                          {t("settings.usage.quota.reset", { time: win().reset_at! })}
                        </Text>
                      </If>
                    </View>
                  );
                }}
              </Each>
            </View>
          )}
        </Each>
      </View>
    </View>
  );
}

function DailyTrendCard(props: { daily: () => DailyUsageRow[] }) {
  const metric = signal<ChartMetric>("tokens");
  const hoverIndex = signal<number | null>(null);
  const rows = () => props.daily();
  const activeRow = () => {
    const list = rows();
    if (list.length === 0) return null;
    const idx = hoverIndex();
    if (idx != null && idx >= 0 && idx < list.length) return list[idx];
    return list[list.length - 1];
  };

  const maxY = computed(() => {
    const list = rows();
    if (list.length === 0) return 10;
    if (metric() === "tokens") {
      const hi = Math.max(...list.map((d) => d.total_tokens), 1);
      return Math.ceil(hi * 1.15);
    }
    const hi = Math.max(...list.map((d) => Math.max(d.api_estimated_usd, d.plan_equivalent_usd)), 0.01);
    return Number((hi * 1.15).toFixed(4));
  });

  const yTicks = computed(() => {
    const top = maxY();
    return [0, top * 0.5, top];
  });

  const labelStep = computed(() => {
    const len = rows().length;
    if (len <= 7) return 1;
    if (len <= 16) return 2;
    return Math.ceil(len / 7);
  });

  const inputColor = "#3b82f6";
  const cacheReadColor = "#10b981";
  const cacheWriteColor = "#f59e0b";
  const outputColor = "#8b5cf6";

  return (
    <View testID="usage-daily-chart" class="gap-3 rounded-xl border border-border bg-card p-4">
      <View class="flex-row items-center justify-between gap-3">
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="text-sm font-medium text-foreground">{t("settings.usage.chart.title")}</Text>
          <If when={activeRow()}>
            {(row) => (
              <View class="flex-row flex-wrap items-center gap-3">
                <Text class="font-mono text-xs text-muted-foreground">{row().day}</Text>
                <If when={metric() === "tokens"}>
                  <LegendDot color={inputColor} label={t("settings.usage.chart.legend_input")} value={formatTokens(row().input_tokens)} />
                  <LegendDot color={cacheReadColor} label={t("settings.usage.chart.legend_cache_read")} value={formatTokens(row().cache_read_tokens)} />
                  <LegendDot color={cacheWriteColor} label={t("settings.usage.chart.legend_cache_write")} value={formatTokens(row().cache_write_tokens)} />
                  <LegendDot color={outputColor} label={t("settings.usage.chart.legend_output")} value={formatTokens(row().output_tokens)} />
                </If>
                <If when={metric() === "cost"}>
                  <LegendDot color={inputColor} label={t("settings.usage.chart.legend_api_usd")} value={formatUsd(row().api_estimated_usd)} />
                  <LegendDot color={cacheReadColor} label={t("settings.usage.chart.legend_plan_usd")} value={formatUsd(row().plan_equivalent_usd)} />
                </If>
              </View>
            )}
          </If>
        </View>
        <Segmented<ChartMetric>
          testID="usage-chart-metric"
          options={[
            { value: "tokens", label: t("settings.usage.chart.metric_tokens") },
            { value: "cost", label: t("settings.usage.chart.metric_cost") },
          ]}
          value={metric()}
          onChange={(next) => {
            metric.set(next);
            hoverIndex.set(null);
          }}
        />
      </View>
      <If when={rows().length === 0}>
        <View class="h-44 items-center justify-center rounded-lg border border-dashed border-border">
          <Text class="text-xs text-muted-foreground">{t("settings.usage.chart.empty")}</Text>
        </View>
      </If>
      <If when={rows().length > 0}>
        <Plot
          data={rows()}
          xScale={{ type: "band", paddingInner: 0.28, paddingOuter: 0.12, maxBandWidth: 36, groupPadding: 0.12 }}
          yScale={{ type: "linear", domain: [0, maxY()] }}
          onHoverChange={({ index }) => hoverIndex.set(index)}
          style={{ height: 184, marginRight: 54, marginBottom: 24 }}
        >
          <Grid y={yTicks()} style={{ stroke: token("border"), strokeWidth: 1, opacity: 0.45 }} />
          <If when={metric() === "tokens"}>
            <Bar value="input_tokens" stack="tokens" cornerRadii={0} inactiveOpacity={0.45} style={{ fill: inputColor }} />
            <Bar value="cache_read_tokens" stack="tokens" cornerRadii={0} inactiveOpacity={0.45} style={{ fill: cacheReadColor }} />
            <Bar value="cache_write_tokens" stack="tokens" cornerRadii={0} inactiveOpacity={0.45} style={{ fill: cacheWriteColor }} />
            <Bar value="output_tokens" stack="tokens" cornerRadii={2} inactiveOpacity={0.45} style={{ fill: outputColor }} />
          </If>
          <If when={metric() === "cost"}>
            <Bar value="api_estimated_usd" cornerRadii={2} inactiveOpacity={0.45} style={{ fill: inputColor }} />
            <Bar value="plan_equivalent_usd" cornerRadii={2} inactiveOpacity={0.45} style={{ fill: cacheReadColor }} />
          </If>
          <PlotAxis
            placement="right"
            tickValues={yTicks()}
            format={(v) => (metric() === "tokens" ? formatTokens(v) : formatUsd(v))}
            labelStyle={{ fontSize: 10, color: token("muted-foreground"), width: 50, paddingLeft: 6, textAlign: "right" }}
          />
          <PlotAxis
            format={(v) => {
              const idx = Math.round(v);
              const list = rows();
              if (idx < 0 || idx >= list.length) return "";
              const step = labelStep();
              if (idx % step !== 0 && idx !== list.length - 1) return "";
              return list[idx].day.slice(5);
            }}
            labelStyle={{ fontSize: 10, color: token("muted-foreground"), paddingTop: 6 }}
          />
        </Plot>
      </If>
    </View>
  );
}

export function UsageSettings(props: UiContext & {
  initialTab?: UsageBreakdownTab;
  initialSessionId?: string | null;
  navNonce?: number;
}) {
  const { store } = props;
  const range = signal<RangePreset>("30d");
  const providerFilter = signal<string>(ALL_FILTER);
  const modelFilter = signal<string>(ALL_FILTER);
  const workspaceFilter = signal<string>(ALL_FILTER);
  const activeTab = signal<UsageBreakdownTab>(props.initialTab ?? "providers");
  const logPage = signal(0);
  const logSourceFilter = signal<string>(ALL_FILTER);
  const logStatusFilter = signal<LogStatusFilter>(ALL_FILTER);
  const logSessionFilter = signal<string | null>(props.initialSessionId ?? null);
  const logSearchInput = signal("");
  const logSearchApplied = signal("");
  const expandedRowKey = signal<string | null>(null);
  const exportStatus = signal<string>("");
  const exporting = signal(false);
  let searchTimer: ReturnType<typeof setTimeout> | null = null;
  let exportTimer: ReturnType<typeof setTimeout> | null = null;

  const queryParams = () => ({
    provider: providerFilter() === ALL_FILTER ? null : providerFilter(),
    model: modelFilter() === ALL_FILTER ? null : modelFilter(),
    workspace: workspaceFilter() === ALL_FILTER ? null : workspaceFilter(),
    range_start_ms: rangeStartMs(range()),
  });

  const logQueryParams = () => {
    const statusRaw = logStatusFilter();
    const status: "ok" | "error" | null = statusRaw === ALL_FILTER ? null : statusRaw;
    return {
      ...queryParams(),
      session_id: logSessionFilter(),
      source: logSourceFilter() === ALL_FILTER ? null : logSourceFilter(),
      status,
      search: logSearchApplied().trim() || null,
    };
  };

  const reload = (refreshPricing = false) => {
    const params = queryParams();
    void store.fetchUsageReport({ ...params, refresh_pricing: refreshPricing });
    void store.fetchUsageRequestLog({
      ...logQueryParams(),
      page: logPage(),
      page_size: LOG_PAGE_SIZE,
    });
  };

  effect(() => {
    const nonce = props.navNonce ?? 0;
    const targetTab = props.initialTab;
    const targetSession = props.initialSessionId ?? null;
    if (nonce <= 0) return;
    queueMicrotask(() => {
      if (targetTab) activeTab.set(targetTab);
      logSessionFilter.set(targetSession);
      logPage.set(0);
      expandedRowKey.set(null);
    });
  });

  const daemonDisconnected = () => Boolean(props.desktopConn && store.connectionState() !== "connected");

  effect(() => {
    const params = queryParams();
    if (daemonDisconnected()) return;
    queueMicrotask(() => {
      void store.fetchUsageReport({ ...params, refresh_pricing: false });
    });
  });

  effect(() => {
    const page = logPage();
    const params = logQueryParams();
    if (daemonDisconnected()) return;
    queueMicrotask(() => {
      void store.fetchUsageRequestLog({ ...params, page, page_size: LOG_PAGE_SIZE });
    });
  });

  const handleLogSearchChange = (next: string) => {
    logSearchInput.set(next);
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      logPage.set(0);
      logSearchApplied.set(next);
    }, 220);
  };

  const handleLogSearchSubmit = () => {
    if (searchTimer) {
      clearTimeout(searchTimer);
      searchTimer = null;
    }
    logPage.set(0);
    logSearchApplied.set(logSearchInput());
  };

  const setExportNotice = (message: string) => {
    exportStatus.set(message);
    if (exportTimer) clearTimeout(exportTimer);
    exportTimer = setTimeout(() => exportStatus.set(""), 2500);
  };

  const handleExportLogs = (format: "csv" | "json") => {
    if (exporting()) return;
    exporting.set(true);
    void store
      .queryUsageRequestLog({ ...logQueryParams(), page: 0, page_size: LOG_EXPORT_LIMIT })
      .then(async (page) => {
        if (!page.rows.length) {
          setExportNotice(t("settings.usage.log.export_empty"));
          return;
        }
        const payload =
          format === "csv"
            ? requestLogsToCsv(page.rows)
            : JSON.stringify(page.rows, null, 2);
        const stamp = new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-");
        const fileName = `pig-code-api-logs-${stamp}.${format}`;
        try {
          const targetPath = await FileDialog.saveFile({
            fileName,
            filters: [
              {
                name: format === "csv" ? "CSV" : "JSON",
                extensions: [format],
              },
            ],
          });
          if (!targetPath) return;
          await fs.writeFile(targetPath, payload);
          setExportNotice(t("settings.usage.log.saved_file", { count: page.rows.length }));
          return;
        } catch (dialogError) {
          const code = (dialogError as { code?: string } | null)?.code;
          if (code !== "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM") {
            // Fall back to clipboard if saveFile is unavailable in headless/test hosts.
            await Clipboard.writeText(payload);
            setExportNotice(t("settings.usage.log.exported", { count: page.rows.length }));
            return;
          }
        }
        await Clipboard.writeText(payload);
        setExportNotice(t("settings.usage.log.exported", { count: page.rows.length }));
      })
      .catch((error) => {
        store.usageError.set(error instanceof Error ? error.message : String(error));
      })
      .finally(() => {
        exporting.set(false);
      });
  };

  const sessionFilterLabel = () => {
    const sid = logSessionFilter();
    if (!sid) return "";
    const meta = store.sessions().find((s) => s.id === sid);
    const title = meta?.title?.trim();
    if (title) return title;
    return sid.length > 14 ? `${sid.slice(0, 14)}…` : sid;
  };

  const report = () => store.usageReport();
  const summary = () => report()?.summary ?? null;
  const planProviders = computed(() =>
    (report()?.by_provider ?? []).filter((p) => p.billing_mode === "plan"),
  );
  const hasQuotaPlugin = computed(() =>
    store.pluginPackages().some(
      (pkg) => pkg.id === "com.pigcode.ext.provider-quotas" && pkg.enabled,
    ),
  );
  const handleRefreshQuotas = () => {
    void store.refreshProviderQuotas().then((ok) => {
      if (ok) reload(false);
    });
  };
  const maxProviderTokens = computed(() =>
    Math.max(1, ...(report()?.by_provider ?? []).map((p) => p.tokens)),
  );
  const maxModelTokens = computed(() =>
    Math.max(1, ...(report()?.by_model ?? []).map((m) => m.tokens)),
  );
  const maxWorkspaceTokens = computed(() =>
    Math.max(1, ...(report()?.by_workspace ?? []).map((w) => w.tokens)),
  );
  const maxBotTokens = computed(() =>
    Math.max(1, ...(report()?.by_bot ?? []).map((b) => b.tokens)),
  );

  const costBadgeText = (mode: ProviderBillingMode, usd: number, matched: boolean): string => {
    if (mode === "free") return t("settings.usage.table.free_label");
    if (!matched) return t("settings.usage.table.unpriced");
    return mode === "plan"
      ? t("settings.usage.table.plan_ref_short", { usd: formatUsd(usd) })
      : t("settings.usage.table.api_ref_short", { usd: formatUsd(usd) });
  };

  const logData = () => store.usageRequestLog();
  const totalLogPages = () => {
    const total = logData()?.total ?? 0;
    return Math.max(1, Math.ceil(total / LOG_PAGE_SIZE));
  };

  return (
    <Scroll testID="usage-settings-page" class="min-w-0 flex-1">
      <View class="mx-auto w-full max-w-5xl gap-4 px-6 py-6">
        {/* Header */}
        <View class="flex-row items-start justify-between gap-4">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-lg font-semibold text-foreground">{t("settings.usage.title")}</Text>
            <Text class="text-xs text-muted-foreground">{t("settings.usage.description")}</Text>
          </View>
          <View class="shrink-0 flex-row items-center gap-2">
            <If when={Boolean(report())}>
              <Text class="rounded bg-muted px-2 py-1 text-[11px] text-muted-foreground">
                {t(report()!.pricing_loaded ? "settings.usage.pricing_synced" : "settings.usage.pricing_unavailable")}
              </Text>
            </If>
            <Button
              testID="usage-sync-pricing"
              disabled={store.usageLoading()}
              class="flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-card px-2.5 py-1.5 hover:bg-accent disabled:opacity-50"
              onPress={() => reload(true)}
            >
              <Icon name="globe" size={13} color={token("foreground")} />
              <Text class="text-xs text-foreground">{t("settings.usage.refresh_pricing")}</Text>
            </Button>
            <Button
              testID="usage-refresh"
              disabled={store.usageLoading()}
              class="flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-card px-2.5 py-1.5 hover:bg-accent disabled:opacity-50"
              onPress={() => reload(false)}
            >
              <Icon name="refresh-cw" size={13} class={store.usageLoading() ? "animate-spin" : undefined} color={token("foreground")} />
              <Text class="text-xs text-foreground">{t("settings.usage.refresh")}</Text>
            </Button>
          </View>
        </View>

        <If when={Boolean(store.usageError()) && !daemonDisconnected()}>
          <View class="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2">
            <Text class="text-xs text-destructive">{store.usageError()}</Text>
          </View>
        </If>

        {/* Filter bar */}
        <View class="flex-row flex-wrap items-center gap-2.5">
          <Segmented<RangePreset>
            testID="usage-range"
            options={[
              { value: "7d", label: t("settings.usage.range.7d") },
              { value: "30d", label: t("settings.usage.range.30d") },
              { value: "90d", label: t("settings.usage.range.90d") },
              { value: "all", label: t("settings.usage.range.all") },
            ]}
            value={range()}
            onChange={(next) => {
              logPage.set(0);
              range.set(next);
            }}
          />
          <View class="w-44">
            <Select
              items={[
                { value: ALL_FILTER, title: t("settings.usage.filter.all_providers") },
                ...(report()?.providers ?? []).map((p) => ({ value: p, title: p })),
              ]}
              value={providerFilter()}
              onChange={({ value }) => {
                if (value !== null) {
                  logPage.set(0);
                  providerFilter.set(value);
                }
              }}
              accessibilityLabel={t("settings.usage.filter.all_providers")}
              placement="bottom"
              align="start"
              popupClass="w-56 rounded-xl border border-border bg-popover p-1 shadow-xl"
              itemClass="rounded-(--radius) px-3 py-1.5 hover:bg-accent selected:bg-accent/60"
              renderItem={(item) => <Text style={{ numberOfLines: 1 }} class="text-xs text-foreground">{item.title}</Text>}
              trigger={
                <View role="button" testID="usage-filter-provider" class="h-8 w-full cursor-pointer flex-row items-center rounded-(--radius) border border-border bg-card px-2.5 hover:bg-accent">
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                    {providerFilter() === ALL_FILTER ? t("settings.usage.filter.all_providers") : providerFilter()}
                  </Text>
                  <Icon name="chevron-down" size={12} />
                </View>
              }
            />
          </View>
          <View class="w-48">
            <Select
              items={[
                { value: ALL_FILTER, title: t("settings.usage.filter.all_models") },
                ...(report()?.models ?? []).map((m) => ({ value: m, title: m })),
              ]}
              value={modelFilter()}
              onChange={({ value }) => {
                if (value !== null) {
                  logPage.set(0);
                  modelFilter.set(value);
                }
              }}
              accessibilityLabel={t("settings.usage.filter.all_models")}
              placement="bottom"
              align="start"
              popupClass="w-64 rounded-xl border border-border bg-popover p-1 shadow-xl"
              itemClass="rounded-(--radius) px-3 py-1.5 hover:bg-accent selected:bg-accent/60"
              renderItem={(item) => <Text style={{ numberOfLines: 1 }} class="font-mono text-xs text-foreground">{item.title}</Text>}
              trigger={
                <View role="button" testID="usage-filter-model" class="h-8 w-full cursor-pointer flex-row items-center rounded-(--radius) border border-border bg-card px-2.5 hover:bg-accent">
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                    {modelFilter() === ALL_FILTER ? t("settings.usage.filter.all_models") : modelFilter()}
                  </Text>
                  <Icon name="chevron-down" size={12} />
                </View>
              }
            />
          </View>
          <View class="w-52">
            <Select
              items={[
                { value: ALL_FILTER, title: t("settings.usage.filter.all_workspaces") },
                ...(report()?.workspaces ?? []).map((w) => ({ value: w, title: w })),
              ]}
              value={workspaceFilter()}
              onChange={({ value }) => {
                if (value !== null) {
                  logPage.set(0);
                  workspaceFilter.set(value);
                }
              }}
              accessibilityLabel={t("settings.usage.filter.all_workspaces")}
              placement="bottom"
              align="start"
              popupClass="w-72 rounded-xl border border-border bg-popover p-1 shadow-xl"
              itemClass="rounded-(--radius) px-3 py-1.5 hover:bg-accent selected:bg-accent/60"
              renderItem={(item) => <Text style={{ numberOfLines: 1 }} class="font-mono text-xs text-foreground">{item.title}</Text>}
              trigger={
                <View role="button" testID="usage-filter-workspace" class="h-8 w-full cursor-pointer flex-row items-center rounded-(--radius) border border-border bg-card px-2.5 hover:bg-accent">
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                    {workspaceFilter() === ALL_FILTER ? t("settings.usage.filter.all_workspaces") : workspaceFilter()}
                  </Text>
                  <Icon name="chevron-down" size={12} />
                </View>
              }
            />
          </View>
        </View>

        {/* 4 KPI cards */}
        <View class="flex-row gap-3">
          <KpiCard
            testID="usage-kpi-tokens"
            title={t("settings.usage.kpi.tokens")}
            value={formatTokens(summary()?.range_tokens ?? 0)}
            subtitle={t("settings.usage.kpi.today_sub", {
              today: formatTokens(summary()?.today_tokens ?? 0),
              week: formatTokens(summary()?.last_7_days_tokens ?? 0),
              total: formatTokens(summary()?.total_tokens ?? 0),
            })}
          />
          <KpiCard
            testID="usage-kpi-cache"
            title={t("settings.usage.kpi.cache_hit")}
            value={formatPercent(summary()?.cache_hit_rate ?? 0)}
            subtitle={
              summary()?.avg_ttft_ms != null
                ? t("settings.usage.kpi.requests_ttft", {
                    requests: summary()?.request_count ?? 0,
                    ttft: formatDurationMs(summary()?.avg_ttft_ms),
                  })
                : t("settings.usage.kpi.requests_only", {
                    requests: summary()?.request_count ?? 0,
                  })
            }
          />
          <KpiCard
            testID="usage-kpi-api-spend"
            title={t("settings.usage.kpi.api_spend")}
            value={formatUsd(summary()?.api_estimated_usd ?? 0)}
            subtitle={t("settings.usage.kpi.api_spend_sub", {
              tokens: formatTokens(summary()?.api_tokens ?? 0),
            })}
            extra={
              (summary()?.unpriced_tokens ?? 0) > 0
                ? t("settings.usage.kpi.unpriced_note", { tokens: formatTokens(summary()!.unpriced_tokens) })
                : undefined
            }
          />
          <KpiCard
            testID="usage-kpi-plan-value"
            title={t("settings.usage.kpi.plan_value")}
            value={formatUsd(summary()?.plan_equivalent_usd ?? 0)}
            accentColor={token("primary")}
            subtitle={t("settings.usage.kpi.plan_value_sub", {
              tokens: formatTokens(summary()?.plan_tokens ?? 0),
            })}
          />
        </View>

        {/* Live Plan & Rate-Limit Strip */}
        <If when={planProviders().length > 0 || (report()?.quotas.length ?? 0) > 0 || hasQuotaPlugin()}>
          <PlanQuotaStrip
            planProviders={planProviders()}
            quotas={report()?.quotas ?? []}
            canRefreshQuotas={hasQuotaPlugin()}
            refreshing={store.quotasRefreshing()}
            onRefreshQuotas={handleRefreshQuotas}
          />
        </If>

        {/* Daily Trend Chart */}
        <DailyTrendCard daily={() => report()?.daily ?? []} />

        {/* Breakdown Tabs */}
        <View class="gap-3 rounded-xl border border-border bg-card p-4">
          <View class="flex-row items-center justify-between gap-2">
            <Segmented<UsageBreakdownTab>
              testID="usage-breakdown-tabs"
              options={[
                { value: "providers", label: t("settings.usage.tab.providers"), count: report()?.by_provider.length ?? 0 },
                { value: "models", label: t("settings.usage.tab.models"), count: report()?.by_model.length ?? 0 },
                { value: "workspaces", label: t("settings.usage.tab.workspaces"), count: report()?.by_workspace.length ?? 0 },
                { value: "bots", label: t("settings.usage.tab.bots"), count: report()?.by_bot.length ?? 0 },
                { value: "logs", label: t("settings.usage.tab.logs"), count: logData()?.total ?? summary()?.request_count ?? 0 },
              ]}
              value={activeTab()}
              onChange={(next) => activeTab.set(next)}
            />
          </View>

          {/* Providers tab */}
          <If when={activeTab() === "providers"}>
            <If when={(report()?.by_provider.length ?? 0) === 0}>
              <Text class="py-6 text-center text-xs text-muted-foreground">{t("settings.usage.table.empty")}</Text>
            </If>
            <View class="gap-2">
              <Each of={report()?.by_provider ?? []} key={(row) => row.provider}>
                {(row) => {
                  const pct = () => Math.max(2, Math.round((row().tokens / maxProviderTokens()) * 100));
                  return (
                    <View class="gap-1.5 rounded-lg border border-border/60 bg-background/50 px-3 py-2.5">
                      <View class="flex-row items-center gap-2">
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-medium text-foreground">
                          {row().provider}
                        </Text>
                        <BillingBadge mode={row().billing_mode} />
                        <Text class="font-mono text-xs text-muted-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {t("settings.usage.table.calls", { count: row().requests })}
                        </Text>
                        <Text class="font-mono text-xs text-muted-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {t("settings.usage.table.cache_short", { rate: formatPercent(row().cache_hit_rate) })}
                        </Text>
                        <Text class="w-24 text-right font-mono text-xs text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {costBadgeText(row().billing_mode, row().estimated_usd, row().pricing_matched)}
                        </Text>
                        <Text class="w-20 text-right font-mono text-xs font-semibold text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {formatTokens(row().tokens)}
                        </Text>
                      </View>
                      <View class="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                        <View
                          class="h-full rounded-full"
                          style={{
                            width: `${pct()}%`,
                            backgroundColor: row().billing_mode === "plan" ? token("primary") : "#3b82f6",
                          }}
                        />
                      </View>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>

          {/* Models tab */}
          <If when={activeTab() === "models"}>
            <If when={(report()?.by_model.length ?? 0) === 0}>
              <Text class="py-6 text-center text-xs text-muted-foreground">{t("settings.usage.table.empty")}</Text>
            </If>
            <View class="gap-2">
              <Each of={report()?.by_model ?? []} key={(row) => `${row.provider}::${row.model}`}>
                {(row) => {
                  const pct = () => Math.max(2, Math.round((row().tokens / maxModelTokens()) * 100));
                  return (
                    <View class="gap-1.5 rounded-lg border border-border/60 bg-background/50 px-3 py-2.5">
                      <View class="flex-row items-center gap-2">
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs font-medium text-foreground">
                          {row().model}
                        </Text>
                        <Text style={{ numberOfLines: 1 }} class="max-w-36 text-[11px] text-muted-foreground">
                          {row().provider}
                        </Text>
                        <BillingBadge mode={row().billing_mode} />
                        <Text class="font-mono text-xs text-muted-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {t("settings.usage.table.cache_short", { rate: formatPercent(row().cache_hit_rate) })}
                        </Text>
                        <Text class="w-24 text-right font-mono text-xs text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {costBadgeText(row().billing_mode, row().estimated_usd, row().pricing_matched)}
                        </Text>
                        <Text class="w-20 text-right font-mono text-xs font-semibold text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {formatTokens(row().tokens)}
                        </Text>
                      </View>
                      <View class="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                        <View
                          class="h-full rounded-full"
                          style={{
                            width: `${pct()}%`,
                            backgroundColor: row().billing_mode === "plan" ? token("primary") : "#8b5cf6",
                          }}
                        />
                      </View>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>

          {/* Workspaces tab */}
          <If when={activeTab() === "workspaces"}>
            <If when={(report()?.by_workspace.length ?? 0) === 0}>
              <Text class="py-6 text-center text-xs text-muted-foreground">{t("settings.usage.table.empty")}</Text>
            </If>
            <View class="gap-2">
              <Each of={report()?.by_workspace ?? []} key={(row) => row.workspace}>
                {(row) => {
                  const pct = () => Math.max(2, Math.round((row().tokens / maxWorkspaceTokens()) * 100));
                  return (
                    <View class="gap-1.5 rounded-lg border border-border/60 bg-background/50 px-3 py-2.5">
                      <View class="flex-row items-center gap-2">
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
                          {row().workspace}
                        </Text>
                        <Text class="font-mono text-xs text-muted-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {t("settings.usage.table.calls", { count: row().requests })}
                        </Text>
                        <If when={row().api_estimated_usd > 0}>
                          <Text class="font-mono text-xs text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                            {t("settings.usage.table.api_ref_short", { usd: formatUsd(row().api_estimated_usd) })}
                          </Text>
                        </If>
                        <If when={row().plan_equivalent_usd > 0}>
                          <Text class="font-mono text-xs" style={{ color: token("primary"), fontVariant: ["tabular-nums"] }}>
                            {t("settings.usage.table.plan_ref_short", { usd: formatUsd(row().plan_equivalent_usd) })}
                          </Text>
                        </If>
                        <Text class="w-20 text-right font-mono text-xs font-semibold text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {formatTokens(row().tokens)}
                        </Text>
                      </View>
                      <View class="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                        <View class="h-full rounded-full bg-primary/70" style={{ width: `${pct()}%` }} />
                      </View>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>

          {/* Bots tab */}
          <If when={activeTab() === "bots"}>
            <If when={(report()?.by_bot.length ?? 0) === 0}>
              <Text class="py-6 text-center text-xs text-muted-foreground">{t("settings.usage.table.empty")}</Text>
            </If>
            <View class="gap-2">
              <Each of={report()?.by_bot ?? []} key={(row) => row.bot_id}>
                {(row) => {
                  const pct = () => Math.max(2, Math.round((row().tokens / maxBotTokens()) * 100));
                  return (
                    <View class="gap-1.5 rounded-lg border border-border/60 bg-background/50 px-3 py-2.5">
                      <View class="flex-row items-center gap-2">
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-medium text-foreground">
                          {row().bot_name}
                        </Text>
                        <Text class="font-mono text-xs text-muted-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {t("settings.usage.table.calls", { count: row().requests })}
                        </Text>
                        <If when={row().api_estimated_usd > 0}>
                          <Text class="font-mono text-xs text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                            {t("settings.usage.table.api_ref_short", { usd: formatUsd(row().api_estimated_usd) })}
                          </Text>
                        </If>
                        <If when={row().plan_equivalent_usd > 0}>
                          <Text class="font-mono text-xs" style={{ color: token("primary"), fontVariant: ["tabular-nums"] }}>
                            {t("settings.usage.table.plan_ref_short", { usd: formatUsd(row().plan_equivalent_usd) })}
                          </Text>
                        </If>
                        <Text class="w-20 text-right font-mono text-xs font-semibold text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {formatTokens(row().tokens)}
                        </Text>
                      </View>
                      <View class="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                        <View class="h-full rounded-full bg-primary/70" style={{ width: `${pct()}%` }} />
                      </View>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>

          {/* Request log tab */}
          <If when={activeTab() === "logs"}>
            {/* Log sub-filter & export bar */}
            <View class="gap-2">
              <View class="flex-row flex-wrap items-center gap-2">
                <View class="w-36">
                  <Select
                    items={[
                      { value: ALL_FILTER, title: t("settings.usage.log.all_sources") },
                      { value: "main", title: t("settings.usage.log.source_main") },
                      { value: "subagent", title: t("settings.usage.log.source_subagent") },
                      { value: "guardian", title: t("settings.usage.log.source_guardian") },
                      { value: "compact", title: t("settings.usage.log.source_compact") },
                      { value: "title", title: t("settings.usage.log.source_title") },
                      { value: "plugin", title: t("settings.usage.log.source_plugin") },
                    ]}
                    value={logSourceFilter()}
                    onChange={({ value }) => {
                      if (value !== null) {
                        logPage.set(0);
                        logSourceFilter.set(value);
                      }
                    }}
                    accessibilityLabel={t("settings.usage.log.all_sources")}
                    placement="bottom"
                    align="start"
                    popupClass="w-44 rounded-xl border border-border bg-popover p-1 shadow-xl"
                    itemClass="rounded-(--radius) px-3 py-1.5 hover:bg-accent selected:bg-accent/60"
                    renderItem={(item) => <Text style={{ numberOfLines: 1 }} class="text-xs text-foreground">{item.title}</Text>}
                    trigger={
                      <View role="button" testID="usage-log-filter-source" class="h-8 w-full cursor-pointer flex-row items-center rounded-(--radius) border border-border bg-background px-2.5 hover:bg-accent">
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                          {logSourceFilter() === ALL_FILTER
                            ? t("settings.usage.log.all_sources")
                            : formatSourceLabel(logSourceFilter())}
                        </Text>
                        <Icon name="chevron-down" size={12} />
                      </View>
                    }
                  />
                </View>

                <Segmented<LogStatusFilter>
                  testID="usage-log-filter-status"
                  options={[
                    { value: ALL_FILTER, label: t("settings.usage.log.status_all") },
                    { value: "ok", label: t("settings.usage.log.status_ok") },
                    { value: "error", label: t("settings.usage.log.status_error") },
                  ]}
                  value={logStatusFilter()}
                  onChange={(next) => {
                    logPage.set(0);
                    logStatusFilter.set(next);
                  }}
                />

                <View class="min-w-52 flex-1 flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-background px-2.5">
                  <Icon name="search" size={12} color={token("muted-foreground")} />
                  <Input
                    testID="usage-log-search"
                    value={logSearchInput()}
                    placeholder={t("settings.usage.log.search_placeholder")}
                    autoCorrect={false}
                    onChange={({ value }) => handleLogSearchChange(value)}
                    onSubmit={handleLogSearchSubmit}
                    class="h-8 min-w-0 flex-1 bg-transparent text-xs text-foreground"
                  />
                  <If when={logSearchInput().length > 0}>
                    <Button
                      testID="usage-log-search-clear"
                      class="rounded p-0.5 hover:bg-accent"
                      onPress={() => {
                        if (searchTimer) {
                          clearTimeout(searchTimer);
                          searchTimer = null;
                        }
                        logSearchInput.set("");
                        logSearchApplied.set("");
                        logPage.set(0);
                      }}
                    >
                      <Icon name="x" size={12} color={token("muted-foreground")} />
                    </Button>
                  </If>
                </View>

                <View class="flex-row items-center gap-1.5">
                  <Button
                    testID="usage-log-export-csv"
                    disabled={exporting() || (logData()?.total ?? 0) === 0}
                    class="h-8 flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-background px-2.5 hover:bg-accent disabled:opacity-40"
                    onPress={() => handleExportLogs("csv")}
                  >
                    <Icon name="download" size={12} color={token("foreground")} />
                    <Text class="text-xs text-foreground">{t("settings.usage.log.export_csv")}</Text>
                  </Button>
                  <Button
                    testID="usage-log-export-json"
                    disabled={exporting() || (logData()?.total ?? 0) === 0}
                    class="h-8 flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-background px-2.5 hover:bg-accent disabled:opacity-40"
                    onPress={() => handleExportLogs("json")}
                  >
                    <Icon name="copy" size={12} color={token("foreground")} />
                    <Text class="text-xs text-foreground">{t("settings.usage.log.export_json")}</Text>
                  </Button>
                </View>
              </View>

              <If when={Boolean(logSessionFilter()) || Boolean(store.current()) || Boolean(exportStatus())}>
                <View class="flex-row flex-wrap items-center justify-between gap-2">
                  <View class="flex-row flex-wrap items-center gap-2">
                    <If when={Boolean(logSessionFilter())}>
                      <View testID="usage-log-session-chip" class="flex-row items-center gap-1.5 rounded-full border border-primary/30 bg-primary/10 px-2.5 py-0.5">
                        <Text class="text-[11px] font-medium" style={{ color: token("primary") }}>
                          {t("settings.usage.log.session_chip", { label: sessionFilterLabel() })}
                        </Text>
                        <Button
                          testID="usage-log-session-clear"
                          class="rounded-full p-0.5 hover:bg-primary/20"
                          onPress={() => {
                            logPage.set(0);
                            logSessionFilter.set(null);
                          }}
                        >
                          <Icon name="x" size={11} color={token("primary")} />
                        </Button>
                      </View>
                    </If>
                    <If when={Boolean(store.current()) && logSessionFilter() !== store.current()}>
                      <Button
                        testID="usage-log-current-session"
                        class="flex-row items-center gap-1 rounded-full border border-border bg-background px-2.5 py-0.5 hover:bg-accent"
                        onPress={() => {
                          logPage.set(0);
                          logSessionFilter.set(store.current());
                        }}
                      >
                        <Icon name="file-text" size={11} color={token("muted-foreground")} />
                        <Text class="text-[11px] text-muted-foreground">{t("settings.usage.log.current_session")}</Text>
                      </Button>
                    </If>
                  </View>
                  <If when={Boolean(exportStatus())}>
                    <Text testID="usage-log-export-status" class="text-[11px]" style={{ color: token("primary") }}>
                      {exportStatus()}
                    </Text>
                  </If>
                </View>
              </If>
            </View>

            <If when={(logData()?.rows.length ?? 0) === 0}>
              <Text class="py-6 text-center text-xs text-muted-foreground">{t("settings.usage.table.empty")}</Text>
            </If>
            <View class="gap-1.5">
              <Each of={logData()?.rows ?? []} key={(row, idx) => `${row.id ?? row.started_at_ms}-${idx}`}>
                {(row, idx) => {
                  const rowKey = () => `${row().id ?? row().started_at_ms}-${idx()}`;
                  const isExpanded = () => expandedRowKey() === rowKey();
                  const isError = () => row().finish === "error" || Boolean(row().error);
                  const totalTok = () =>
                    row().input_tokens + row().cache_read_tokens + row().cache_write_tokens + row().output_tokens;
                  const traceEntries = () =>
                    [
                      { label: "request_id", value: row().ids.request_id },
                      { label: "trace_id", value: row().ids.trace_id },
                      { label: "response_id", value: row().ids.response_id },
                      { label: "cf_ray", value: row().ids.cf_ray },
                    ].filter((entry): entry is { label: string; value: string } => Boolean(entry.value));
                  const copyIdKey = (suffix: string) => `usage-log-${rowKey()}-${suffix}`;
                  return (
                    <View class="rounded-lg border border-border/60 bg-background/50">
                      <Button
                        testID={`usage-log-row-${idx()}`}
                        class="w-full gap-1 px-3 py-2 hover:bg-accent/40"
                        onPress={() =>
                          expandedRowKey.set(isExpanded() ? null : rowKey())
                        }
                      >
                        <View class="w-full flex-row items-center gap-2">
                          <Icon
                            name={isExpanded() ? "chevron-down" : "chevron-right"}
                            size={12}
                            color={token("muted-foreground")}
                          />
                          <Text class="shrink-0 font-mono text-[11px] text-muted-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                            {formatTimestamp(row().started_at_ms)}
                          </Text>
                          <View class={`shrink-0 rounded px-1.5 py-0.5 ${isError() ? "bg-destructive/15" : "bg-muted"}`}>
                            <Text class={`text-[10px] font-medium ${isError() ? "text-destructive" : "text-foreground"}`}>
                              {isError()
                                ? `${t("settings.usage.table.status_err")}${row().http_status ? ` ${row().http_status}` : ""}`
                                : t("settings.usage.table.status_ok")}
                            </Text>
                          </View>
                          <If when={Boolean(row().source)}>
                            <View class="shrink-0 rounded bg-muted/80 px-1.5 py-0.5">
                              <Text class="text-[10px] font-medium text-muted-foreground">
                                {formatSourceLabel(row().source)}
                              </Text>
                            </View>
                          </If>
                          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left font-mono text-xs text-foreground">
                            {row().model}
                          </Text>
                          <Text style={{ numberOfLines: 1 }} class="max-w-32 text-[11px] text-muted-foreground">
                            {row().provider}
                          </Text>
                          <BillingBadge mode={row().billing_mode} />
                          <Text class="font-mono text-[11px] text-muted-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                            {formatDurationMs(row().duration_ms)}
                          </Text>
                          <Text class="w-16 text-right font-mono text-xs font-medium text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                            {row().usage_reported ? formatTokens(totalTok()) : "—"}
                          </Text>
                        </View>
                        <View class="w-full flex-row items-center justify-between gap-2 pl-5">
                          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left font-mono text-[10px] text-muted-foreground">
                            {row().usage_reported
                              ? `${t("settings.usage.table.in_out", {
                                  input: formatTokens(row().input_tokens),
                                  cacheRead: formatTokens(row().cache_read_tokens),
                                  cacheWrite: formatTokens(row().cache_write_tokens),
                                  output: formatTokens(row().output_tokens),
                                })}${row().cache_hit_rate ? ` · ${t("settings.usage.table.cache_short", { rate: formatPercent(row().cache_hit_rate!) })}` : ""}${row().ttft_ms != null ? ` · TTFT ${formatDurationMs(row().ttft_ms)}` : ""}`
                              : row().error || row().finish}
                          </Text>
                          <If when={Boolean(row().session_title || row().session_id)}>
                            <Text style={{ numberOfLines: 1 }} class="max-w-44 text-[10px] text-muted-foreground">
                              {row().session_title || row().session_id}
                            </Text>
                          </If>
                          <If when={row().estimated_usd != null && row().billing_mode !== "free"}>
                            <Text class="shrink-0 font-mono text-[10px] text-muted-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                              {costBadgeText(row().billing_mode, row().estimated_usd!, true)}
                            </Text>
                          </If>
                        </View>
                      </Button>

                      <If when={isExpanded()}>
                        <View testID={`usage-log-detail-${idx()}`} class="gap-2.5 border-t border-border/60 bg-card/40 px-4 py-3">
                          <View class="flex-row flex-wrap gap-x-6 gap-y-2">
                            <If when={Boolean(row().session_id)}>
                              <View class="min-w-48 gap-0.5">
                                <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_session")}</Text>
                                <Text class="text-xs text-foreground">
                                  {row().session_title ? `${row().session_title} (${row().session_id})` : row().session_id}
                                </Text>
                              </View>
                            </If>
                            <View class="min-w-24 gap-0.5">
                              <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_source")}</Text>
                              <Text class="text-xs text-foreground">{formatSourceLabel(row().source)}</Text>
                            </View>
                            <If when={Boolean(row().api_format)}>
                              <View class="min-w-28 gap-0.5">
                                <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_format")}</Text>
                                <Text class="font-mono text-xs text-foreground">{row().api_format}</Text>
                              </View>
                            </If>
                            <View class="min-w-20 gap-0.5">
                              <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_finish")}</Text>
                              <Text class="font-mono text-xs text-foreground">{row().finish}</Text>
                            </View>
                            <If when={Boolean(row().turn_id) || row().step != null}>
                              <View class="min-w-24 gap-0.5">
                                <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_turn_step")}</Text>
                                <Text class="font-mono text-xs text-foreground">
                                  {`${row().turn_id ?? "—"}${row().step != null ? ` · #${row().step}` : ""}`}
                                </Text>
                              </View>
                            </If>
                            <If when={Boolean(row().agent_id)}>
                              <View class="min-w-24 gap-0.5">
                                <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_agent")}</Text>
                                <Text class="font-mono text-xs text-foreground">{row().agent_id}</Text>
                              </View>
                            </If>
                            <If when={row().http_status != null}>
                              <View class="min-w-20 gap-0.5">
                                <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_http")}</Text>
                                <Text class="font-mono text-xs text-foreground">{String(row().http_status)}</Text>
                              </View>
                            </If>
                            <If when={(row().retry_count ?? 0) > 0}>
                              <View class="min-w-16 gap-0.5">
                                <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_retries")}</Text>
                                <Text class="font-mono text-xs text-foreground">{String(row().retry_count)}</Text>
                              </View>
                            </If>
                            <View class="min-w-28 gap-0.5">
                              <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_timing")}</Text>
                              <Text class="font-mono text-xs text-foreground">
                                {`${formatDurationMs(row().duration_ms)} / ${formatDurationMs(row().ttft_ms)}`}
                              </Text>
                            </View>
                            <If when={(row().reasoning_output_tokens ?? 0) > 0}>
                              <View class="min-w-24 gap-0.5">
                                <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_reasoning")}</Text>
                                <Text class="font-mono text-xs text-foreground">{formatTokens(row().reasoning_output_tokens!)}</Text>
                              </View>
                            </If>
                            <If when={(row().context_window ?? 0) > 0}>
                              <View class="min-w-32 gap-0.5">
                                <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_context")}</Text>
                                <Text class="font-mono text-xs text-foreground">
                                  {`${formatTokens(row().used_tokens ?? 0)} / ${formatTokens(row().context_window!)}`}
                                </Text>
                              </View>
                            </If>
                            <If when={Boolean(row().workspace)}>
                              <View class="min-w-48 gap-0.5">
                                <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_workspace")}</Text>
                                <Text class="font-mono text-xs text-foreground">{row().workspace}</Text>
                              </View>
                            </If>
                          </View>

                          <If when={traceEntries().length > 0}>
                            <View class="gap-1">
                              <Text class="text-[10px] text-muted-foreground">{t("settings.usage.log.detail_ids")}</Text>
                              <View class="flex-row flex-wrap gap-1.5">
                                <Each of={traceEntries()} key={(entry) => entry.label}>
                                  {(entry) => (
                                    <Button
                                      testID={`usage-log-copy-${idx()}-${entry().label}`}
                                      class="flex-row items-center gap-1.5 rounded border border-border bg-background px-2 py-1 hover:bg-accent"
                                      onPress={() =>
                                        void Clipboard.writeText(entry().value).then(() =>
                                          store.markCopied(copyIdKey(entry().label)),
                                        )
                                      }
                                    >
                                      <Text class="font-mono text-[10px] text-muted-foreground">{`${entry().label}:`}</Text>
                                      <Text class="font-mono text-[10px] text-foreground">{entry().value}</Text>
                                      <Icon
                                        name={store.copiedItems()[copyIdKey(entry().label)] ? "check" : "copy"}
                                        size={10}
                                        color={store.copiedItems()[copyIdKey(entry().label)] ? token("primary") : token("muted-foreground")}
                                      />
                                    </Button>
                                  )}
                                </Each>
                              </View>
                            </View>
                          </If>

                          <If when={Boolean(row().error)}>
                            <View class="gap-1 rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2">
                              <Text class="text-[10px] font-medium text-destructive">{t("settings.usage.log.detail_error")}</Text>
                              <Text class="font-mono text-xs text-destructive">{row().error}</Text>
                            </View>
                          </If>

                          <View class="flex-row items-center gap-2 pt-0.5">
                            <Button
                              testID={`usage-log-copy-json-${idx()}`}
                              class="flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-accent"
                              onPress={() =>
                                void Clipboard.writeText(JSON.stringify(row(), null, 2)).then(() =>
                                  store.markCopied(copyIdKey("json")),
                                )
                              }
                            >
                              <Icon
                                name={store.copiedItems()[copyIdKey("json")] ? "check" : "copy"}
                                size={11}
                                color={store.copiedItems()[copyIdKey("json")] ? token("primary") : token("foreground")}
                              />
                              <Text class="text-[11px] text-foreground">
                                {store.copiedItems()[copyIdKey("json")]
                                  ? t("settings.usage.log.copied")
                                  : t("settings.usage.log.copy_row_json")}
                              </Text>
                            </Button>
                            <If when={Boolean(row().session_id) && logSessionFilter() !== row().session_id}>
                              <Button
                                testID={`usage-log-filter-session-${idx()}`}
                                class="flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-accent"
                                onPress={() => {
                                  logPage.set(0);
                                  logSessionFilter.set(row().session_id ?? null);
                                }}
                              >
                                <Icon name="file-text" size={11} color={token("foreground")} />
                                <Text class="text-[11px] text-foreground">{t("settings.usage.log.filter_session")}</Text>
                              </Button>
                            </If>
                          </View>
                        </View>
                      </If>
                    </View>
                  );
                }}
              </Each>
            </View>
            <If when={(logData()?.total ?? 0) > LOG_PAGE_SIZE}>
              <View class="flex-row items-center justify-between pt-2">
                <Text class="text-xs text-muted-foreground">
                  {t("settings.usage.table.log_page", {
                    page: logPage() + 1,
                    pages: totalLogPages(),
                    total: logData()?.total ?? 0,
                  })}
                </Text>
                <View class="flex-row items-center gap-2">
                  <Button
                    testID="usage-log-prev"
                    disabled={logPage() === 0 || store.usageLogLoading()}
                    class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent disabled:opacity-40"
                    onPress={() => logPage.update((p) => Math.max(0, p - 1))}
                  >
                    <Text class="text-xs text-foreground">{t("settings.usage.table.prev")}</Text>
                  </Button>
                  <Button
                    testID="usage-log-next"
                    disabled={logPage() + 1 >= totalLogPages() || store.usageLogLoading()}
                    class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent disabled:opacity-40"
                    onPress={() => logPage.update((p) => Math.min(totalLogPages() - 1, p + 1))}
                  >
                    <Text class="text-xs text-foreground">{t("settings.usage.table.next")}</Text>
                  </Button>
                </View>
              </View>
            </If>
          </If>
        </View>
      </View>
    </Scroll>
  );
}
