import { computed, effect, Scroll, signal, Text, token, View } from "nsh";
import { Button, Select } from "nsh/base";
import { Bar, Grid, Plot, PlotAxis } from "nsh/base/plot";
import { t } from "../../i18n";
import type {
  DailyUsageRow,
  ProviderBillingMode,
  ProviderQuotaSnapshot,
  ProviderUsageBreakdown,
} from "../../protocol";
import type { UiContext } from "../../ui-context";
import { Icon } from "../icon";
import { Segmented } from "../segmented";

type RangePreset = "7d" | "30d" | "90d" | "all";
type ChartMetric = "tokens" | "cost";
type BreakdownTab = "providers" | "models" | "workspaces" | "bots" | "logs";

const ALL_FILTER = "__all__";
const LOG_PAGE_SIZE = 20;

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

export function UsageSettings(props: UiContext) {
  const { store } = props;
  const range = signal<RangePreset>("30d");
  const providerFilter = signal<string>(ALL_FILTER);
  const modelFilter = signal<string>(ALL_FILTER);
  const workspaceFilter = signal<string>(ALL_FILTER);
  const activeTab = signal<BreakdownTab>("providers");
  const logPage = signal(0);

  const queryParams = () => ({
    provider: providerFilter() === ALL_FILTER ? null : providerFilter(),
    model: modelFilter() === ALL_FILTER ? null : modelFilter(),
    workspace: workspaceFilter() === ALL_FILTER ? null : workspaceFilter(),
    range_start_ms: rangeStartMs(range()),
  });

  const reload = (refreshPricing = false) => {
    const params = queryParams();
    void store.fetchUsageReport({ ...params, refresh_pricing: refreshPricing });
    if (activeTab() === "logs") {
      void store.fetchUsageRequestLog({ ...params, page: logPage(), page_size: LOG_PAGE_SIZE });
    }
  };

  effect(() => {
    void range();
    void providerFilter();
    void modelFilter();
    void workspaceFilter();
    queueMicrotask(() => {
      logPage.set(0);
      reload(false);
    });
  });

  effect(() => {
    const tab = activeTab();
    const page = logPage();
    if (tab !== "logs") return;
    queueMicrotask(() => {
      void store.fetchUsageRequestLog({ ...queryParams(), page, page_size: LOG_PAGE_SIZE });
    });
  });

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

        <If when={Boolean(store.usageError())}>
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
            onChange={(next) => range.set(next)}
          />
          <View class="w-44">
            <Select
              items={[
                { value: ALL_FILTER, title: t("settings.usage.filter.all_providers") },
                ...(report()?.providers ?? []).map((p) => ({ value: p, title: p })),
              ]}
              value={providerFilter()}
              onChange={({ value }) => { if (value !== null) providerFilter.set(value); }}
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
              onChange={({ value }) => { if (value !== null) modelFilter.set(value); }}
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
              onChange={({ value }) => { if (value !== null) workspaceFilter.set(value); }}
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
            <Segmented<BreakdownTab>
              testID="usage-breakdown-tabs"
              options={[
                { value: "providers", label: t("settings.usage.tab.providers"), count: report()?.by_provider.length ?? 0 },
                { value: "models", label: t("settings.usage.tab.models"), count: report()?.by_model.length ?? 0 },
                { value: "workspaces", label: t("settings.usage.tab.workspaces"), count: report()?.by_workspace.length ?? 0 },
                { value: "bots", label: t("settings.usage.tab.bots"), count: report()?.by_bot.length ?? 0 },
                { value: "logs", label: t("settings.usage.tab.logs") },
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
            <If when={(logData()?.rows.length ?? 0) === 0}>
              <Text class="py-6 text-center text-xs text-muted-foreground">{t("settings.usage.table.empty")}</Text>
            </If>
            <View class="gap-1.5">
              <Each of={logData()?.rows ?? []} key={(row, idx) => `${row.started_at_ms}-${idx}`}>
                {(row) => {
                  const isError = () => row().finish === "error" || Boolean(row().error);
                  const totalTok = () =>
                    row().input_tokens + row().cache_read_tokens + row().cache_write_tokens + row().output_tokens;
                  return (
                    <View class="gap-1 rounded-lg border border-border/60 bg-background/50 px-3 py-2">
                      <View class="flex-row items-center gap-2">
                        <Text class="shrink-0 font-mono text-[11px] text-muted-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                          {formatTimestamp(row().started_at_ms)}
                        </Text>
                        <View class={`shrink-0 rounded px-1.5 py-0.5 ${isError() ? "bg-destructive/15" : "bg-muted"}`}>
                          <Text class={`text-[10px] font-medium ${isError() ? "text-destructive" : "text-foreground"}`}>
                            {isError() ? t("settings.usage.table.status_err") : t("settings.usage.table.status_ok")}
                          </Text>
                        </View>
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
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
                      <View class="flex-row items-center justify-between gap-2">
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-[10px] text-muted-foreground">
                          {row().usage_reported
                            ? t("settings.usage.table.in_out", {
                                input: formatTokens(row().input_tokens),
                                cacheRead: formatTokens(row().cache_read_tokens),
                                cacheWrite: formatTokens(row().cache_write_tokens),
                                output: formatTokens(row().output_tokens),
                              })
                            : row().error || row().finish}
                        </Text>
                        <If when={row().estimated_usd != null && row().billing_mode !== "free"}>
                          <Text class="font-mono text-[10px] text-muted-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                            {costBadgeText(row().billing_mode, row().estimated_usd!, true)}
                          </Text>
                        </If>
                      </View>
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
