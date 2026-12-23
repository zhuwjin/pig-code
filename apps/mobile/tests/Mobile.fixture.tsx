import { mount } from "nsh";
import { MobileApp } from "../app/root";
import { MobileAppController } from "../app/connection";
import { AgentStore } from "../../../packages/client-core";

export function ConnectedMobileFixture() {
  const store = new AgentStore(true, false);
  const controller = new MobileAppController(store);
  controller.hydrated.set(true);
  controller.activeTarget.set({
    kind: "lan",
    url: "ws://192.168.1.42:54321/",
    token: "test-token-123456",
    deviceName: "Office PC",
  });
  store.connectionState.set("connected");
  store.workspaces.set([
    { path: "/work/pig-code", alias: "Pig Code", added_at: 1, hidden: false, remote_device_id: null },
  ]);
  store.sessions.set([
    {
      id: "s-mobile-1",
      title: "Fix mobile layout",
      cwd: "/work/pig-code",
      created_at: Math.floor(Date.now() / 1000) - 300,
      updated_at: Math.floor(Date.now() / 1000) - 120,
      pinned: false,
      archived: false,
      global: false,
    },
    {
      id: "s-mobile-2",
      title: "Multi-question & P0 check",
      cwd: "/work/pig-code",
      created_at: Math.floor(Date.now() / 1000) - 180,
      updated_at: Math.floor(Date.now() / 1000) - 60,
      pinned: false,
      archived: false,
      global: false,
    },
    {
      id: "s-bot-hidden",
      title: "Architect private chat",
      cwd: "/bots/pig-architect",
      bot_id: "bot-arch",
      created_at: Math.floor(Date.now() / 1000) - 90,
      updated_at: Math.floor(Date.now() / 1000) - 30,
      pinned: false,
      archived: false,
      global: false,
    },
  ]);
  store.turns.set({
    "s-mobile-1": [
      {
        id: "turn-1",
        status: "running",
        startedAt: Date.now() - 45_000,
        changes: [],
        hooks: [],
      },
    ],
  });
  (store as unknown as { imageSources: { set: (v: Record<string, string>) => void } }).imageSources.set({
    "s-mobile-1:1": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
  });
  store.items.set({
    "s-mobile-1": [
      {
        kind: "user",
        id: "u1",
        text: "Check the build status",
        files: [],
        imageNums: [1],
        sentAtMs: Date.now() - 60_000,
      },
      {
        kind: "reasoning",
        id: "r1",
        turnId: "turn-1",
        text: "Inspecting workspace crates and build logs.",
        streaming: false,
      },
      {
        kind: "tool",
        id: "t1",
        turnId: "turn-1",
        tool: "Read",
        summary: "Cargo.toml",
        detail: '{"path":"Cargo.toml"}',
        output: "[workspace]\nmembers = [\"crates/*\"]",
        status: "done",
      },
      {
        kind: "markdown",
        id: "m1",
        turnId: "turn-1",
        text: "Everything is **green** across all crates.",
        streaming: false,
      },
    ],
  });
  store.approvals.set({
    "s-mobile-1": [
      {
        requestId: "apr-1",
        tool: "ExecCommand",
        detail: "cargo test --workspace",
        requestedWriteRoots: [],
        availableDecisions: ["Allow", "ApprovedForSession", "Reject"],
      },
    ],
  });
  store.contextUsage.set({
    "s-mobile-1": {
      used: 24_000,
      total: 1_000_000,
      cacheRead: 18_000,
      input: 6_000,
      output: 1_200,
      steps: 4,
      decodeMs: 4_000,
      recentOutput: 1_000,
      recentDecodeMs: 3_000,
      recentTtftMs: 420,
    },
  });
  store.bots.set([
    {
      bot_id: "bot-arch",
      name: "Architect",
      description: "Systems architect",
      model: null,
      provider_id: null,
      model_id: null,
      reasoning_level: null,
      system_prompt: "",
      persona: "",
      avatar: null,
      accent_color: null,
      private_workspace: null,
      allowed_folders: [],
      mcp_servers: [],
      skills: [],
      capabilities: {
        session_dispatch: true,
        control_plane: false,
        subagents: false,
        browser: false,
        desktop: false,
      },
    } as never,
  ]);
  store.teamChannels.set([
    {
      channel_id: "ch-eng",
      name: "engineering",
      description: "Main team room",
      member_bot_ids: ["bot-arch"],
      workspace: "/work/pig-code",
      created_at_ms: Date.now() - 1000,
      updated_at_ms: Date.now(),
    } as never,
  ]);

  store.questions.set({
    "s-mobile-2": {
      requestId: "q-multi-1",
      questions: [
        {
          header: "Database",
          question: "Which storage backend should we use?",
          multi_select: false,
          options: [
            { label: "SQLite", description: "Embedded zero-config database" },
            { label: "Postgres", description: "External relational server" },
          ],
        },
        {
          header: "Cache",
          question: "Add Redis caching layer?",
          multi_select: true,
          options: [
            { label: "In-memory LRU", description: "Local process cache" },
            { label: "Redis", description: "Shared network cache" },
          ],
        },
      ],
    },
  });
  store.todos.set({
    "s-mobile-2": [
      { content: "Build multi-question card", status: "done" },
      { content: "Verify diff sheet", status: "in_progress" },
    ],
  });
  store.sessionChanges.set({
    "s-mobile-2": {
      "src/main.rs": {
        path: "src/main.rs",
        additions: 12,
        deletions: 3,
        unified_diff: "--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,3 +1,3 @@\n fn main() {\n-    println!(\"old\");\n+    println!(\"new\");\n }\n",
      },
    },
  });
  store.queues.set({
    "s-mobile-2": {
      steer: [],
      pending: [
        {
          id: "q-item-1",
          text: "Run cargo test after finishing",
          images: [],
        },
      ],
      paused: null,
      held: null,
    },
  });
  store.skillSnapshots.set({
    user: {
      skills: {
        project_trusted: true,
        skills: [
          {
            name: "review-pr",
            description: "Review pull request diff carefully",
            scope: "user",
            enabled: true,
          },
        ],
      },
    } as never,
  });
  store.config.set({
    default_provider: "demo",
    default_model: "demo-reasoner",
    providers: [
      {
        id: "demo",
        name: "Demo",
        enabled: true,
        models: [
          {
            id: "demo-reasoner",
            name: "Demo Reasoner",
            enabled: true,
            context_window: 200_000,
            reasoning_levels: ["low", "medium", "high"],
            default_reasoning_level: "medium",
          },
        ],
      },
      {
        id: "deepseek",
        name: "DeepSeek",
        icon: "deepseek",
        enabled: true,
        models: [
          {
            id: "deepseek-flash",
            name: "DeepSeek Flash",
            icon: "deepseek",
            enabled: true,
            input_image: true,
            context_window: 1_000_000,
            reasoning_levels: ["low", "high"],
            default_reasoning_level: "high",
          },
        ],
      },
    ],
  } as never);
  store.selectModel("demo", "demo-reasoner");
  store.usageReport.set({
    summary: {
      total_tokens: 4_200_000,
      last_30_days_tokens: 3_200_000,
      last_7_days_tokens: 1_100_000,
      today_tokens: 250_000,
      range_tokens: 3_200_000,
      input_tokens: 600_000,
      cache_read_tokens: 2_100_000,
      cache_write_tokens: 100_000,
      output_tokens: 400_000,
      reasoning_tokens: 80_000,
      request_count: 42,
      error_count: 0,
      avg_ttft_ms: 180,
      cache_hit_rate: 0.75,
      api_estimated_usd: 4.5,
      plan_equivalent_usd: 18.2,
      api_tokens: 1_200_000,
      plan_tokens: 2_000_000,
      free_tokens: 0,
      unpriced_tokens: 0,
    },
    daily: [],
    by_provider: [
      {
        provider: "BigModel Coding Plan",
        billing_mode: "plan",
        plan_name: "GLM Pro",
        monthly_fee: 40,
        currency: "CNY",
        tokens: 2_000_000,
        input_tokens: 300_000,
        cache_read_tokens: 1_400_000,
        cache_write_tokens: 100_000,
        output_tokens: 200_000,
        requests: 25,
        cache_hit_rate: 0.78,
        estimated_usd: 18.2,
        pricing_matched: true,
      },
      {
        provider: "OpenRouter",
        billing_mode: "api",
        tokens: 1_200_000,
        input_tokens: 300_000,
        cache_read_tokens: 700_000,
        cache_write_tokens: 0,
        output_tokens: 200_000,
        requests: 17,
        cache_hit_rate: 0.7,
        estimated_usd: 4.5,
        pricing_matched: true,
      },
    ],
    by_model: [],
    by_workspace: [],
    by_bot: [],
    quotas: [],
    providers: ["BigModel Coding Plan", "OpenRouter"],
    models: [],
    workspaces: [],
    pricing_loaded: true,
    pricing_updated_at: Math.floor(Date.now() / 1000),
  });

  return <MobileApp controller={controller} />;
}

mount(ConnectedMobileFixture);
