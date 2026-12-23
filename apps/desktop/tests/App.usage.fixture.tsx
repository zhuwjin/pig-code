import { mount, signal, View } from "nsh";
import { SettingsPage } from "../app/components/settings/settings-page";
import type { UsageReport, UsageRequestLogPage } from "../app/protocol";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";

const store = new AgentStore(true);
const themeStore = new ThemeStore();

const report: UsageReport = {
  summary: {
    total_tokens: 5_400_000,
    last_30_days_tokens: 4_200_000,
    last_7_days_tokens: 1_800_000,
    today_tokens: 320_000,
    range_tokens: 4_200_000,
    input_tokens: 900_000,
    cache_read_tokens: 2_500_000,
    cache_write_tokens: 200_000,
    output_tokens: 600_000,
    reasoning_tokens: 120_000,
    request_count: 58,
    error_count: 1,
    avg_ttft_ms: 210,
    cache_hit_rate: 2_500_000 / 3_600_000,
    api_estimated_usd: 9.0,
    plan_equivalent_usd: 24.5,
    api_tokens: 1_500_000,
    plan_tokens: 2_200_000,
    free_tokens: 500_000,
    unpriced_tokens: 0,
  },
  daily: [
    {
      day: "2026-12-20",
      input_tokens: 300_000,
      cache_read_tokens: 700_000,
      cache_write_tokens: 50_000,
      output_tokens: 200_000,
      total_tokens: 1_250_000,
      requests: 18,
      api_estimated_usd: 3.1,
      plan_equivalent_usd: 7.4,
    },
    {
      day: "2026-12-21",
      input_tokens: 350_000,
      cache_read_tokens: 1_000_000,
      cache_write_tokens: 90_000,
      output_tokens: 220_000,
      total_tokens: 1_660_000,
      requests: 22,
      api_estimated_usd: 3.4,
      plan_equivalent_usd: 9.6,
    },
    {
      day: "2026-12-22",
      input_tokens: 250_000,
      cache_read_tokens: 800_000,
      cache_write_tokens: 60_000,
      output_tokens: 180_000,
      total_tokens: 1_290_000,
      requests: 18,
      api_estimated_usd: 2.5,
      plan_equivalent_usd: 7.5,
    },
  ],
  by_provider: [
    {
      provider: "BigModel Coding Plan",
      billing_mode: "plan",
      plan_name: "GLM Pro",
      monthly_fee: 40,
      currency: "CNY",
      tokens: 2_200_000,
      input_tokens: 400_000,
      cache_read_tokens: 1_400_000,
      cache_write_tokens: 200_000,
      output_tokens: 200_000,
      requests: 30,
      cache_hit_rate: 0.7,
      estimated_usd: 24.5,
      pricing_matched: true,
    },
    {
      provider: "OpenRouter",
      billing_mode: "api",
      tokens: 1_500_000,
      input_tokens: 300_000,
      cache_read_tokens: 900_000,
      cache_write_tokens: 0,
      output_tokens: 300_000,
      requests: 20,
      cache_hit_rate: 0.75,
      estimated_usd: 9.0,
      pricing_matched: true,
    },
    {
      provider: "Ollama Local",
      billing_mode: "free",
      tokens: 500_000,
      input_tokens: 200_000,
      cache_read_tokens: 200_000,
      cache_write_tokens: 0,
      output_tokens: 100_000,
      requests: 8,
      cache_hit_rate: 0.5,
      estimated_usd: 0,
      pricing_matched: true,
    },
  ],
  by_model: [
    {
      provider: "BigModel Coding Plan",
      model: "glm-5.3",
      billing_mode: "plan",
      tokens: 2_200_000,
      input_tokens: 400_000,
      cache_read_tokens: 1_400_000,
      cache_write_tokens: 200_000,
      output_tokens: 200_000,
      requests: 30,
      cache_hit_rate: 0.7,
      estimated_usd: 24.5,
      pricing_matched: true,
    },
    {
      provider: "OpenRouter",
      model: "claude-sonnet-4-5",
      billing_mode: "api",
      tokens: 1_500_000,
      input_tokens: 300_000,
      cache_read_tokens: 900_000,
      cache_write_tokens: 0,
      output_tokens: 300_000,
      requests: 20,
      cache_hit_rate: 0.75,
      estimated_usd: 9.0,
      pricing_matched: true,
    },
  ],
  by_workspace: [
    {
      workspace: "d:/Code/RustProjects/pig-code",
      tokens: 4_200_000,
      requests: 58,
      cache_hit_rate: 0.694,
      api_estimated_usd: 9.0,
      plan_equivalent_usd: 24.5,
    },
  ],
  by_bot: [
    {
      bot_id: "pig-architect",
      bot_name: "Architect",
      tokens: 1_200_000,
      requests: 15,
      api_estimated_usd: 3.5,
      plan_equivalent_usd: 8.0,
    },
  ],
  quotas: [
    {
      provider: "BigModel Coding Plan",
      source: "http_headers",
      plan_name: "GLM Pro",
      windows: [
        {
          label: "requests",
          used_percent: 62,
          remaining: 38,
          limit: 100,
          reset_at: "2026-12-22T18:00:00Z",
        },
      ],
      updated_at_ms: Date.now(),
    },
  ],
  providers: ["BigModel Coding Plan", "OpenRouter", "Ollama Local"],
  models: ["glm-5.3", "claude-sonnet-4-5", "qwen3-coder"],
  workspaces: ["d:/Code/RustProjects/pig-code"],
  pricing_loaded: true,
  pricing_updated_at: Math.floor(Date.now() / 1000),
};

const logPage: UsageRequestLogPage = {
  total: 2,
  rows: [
    {
      started_at_ms: Date.now() - 12_000,
      workspace: "d:/Code/RustProjects/pig-code",
      provider: "BigModel Coding Plan",
      model: "glm-5.3",
      billing_mode: "plan",
      finish: "stop",
      ids: { request_id: "req-1" },
      usage_reported: true,
      input_tokens: 12_000,
      cache_read_tokens: 40_000,
      cache_write_tokens: 5_000,
      output_tokens: 3_000,
      duration_ms: 2_100,
      ttft_ms: 180,
      estimated_usd: 0.145,
    },
  ],
};

store.usageReport.set(report);
store.usageRequestLog.set(logPage);
store.pluginPackages.set([
  {
    id: "com.pigcode.ext.provider-quotas",
    name: "Provider Quotas & Balances",
    version: "1.0.0",
    digest: "sha256:test",
    enabled: true,
    trusted: true,
    state: "active",
    source: { type: "user" },
    capabilities: [],
  } as never,
]);
let quotaRefreshCalls = 0;
store.refreshProviderQuotas = async () => {
  quotaRefreshCalls += 1;
  store.usageReport.set({
    ...report,
    quotas: [
      ...report.quotas,
      {
        provider: "DeepSeek",
        source: "plugin:com.pigcode.ext.provider-quotas",
        plan_name: null,
        balance_text: `¥${(42.8 - quotaRefreshCalls).toFixed(2)}`,
        windows: [],
        updated_at_ms: Date.now(),
      },
    ],
  });
  return true;
};
store.fetchUsageReport = async () => {
  return store.usageReport() ?? report;
};
store.fetchUsageRequestLog = async () => {
  store.usageRequestLog.set(logPage);
  return logPage;
};

const page = signal<"usage">("usage");

function UsageFixture() {
  return (
    <View class="h-full w-full bg-background">
      <SettingsPage
        store={store}
        themeStore={themeStore}
        page={page()}
        extensionsTab="mcp"
        hostsTab="devices"
        onSelectExtensionsTab={() => {}}
        onSelectHostsTab={() => {}}
      />
    </View>
  );
}

mount(UsageFixture);
