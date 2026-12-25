import { expect, open, test } from "nsh/test";
import {
  activitySummary,
  buildConversationRows,
  conversationRowsEqual,
  effectiveToolName,
  flattenConversationRows,
  formatClock,
  groupConversationActivity,
  formatTokens,
  mentionSegments,
  orbVariantForActiveTurn,
  orbVariantForTool,
  parseReadOutput,
  parseSearchOutput,
  parseUiActionEnvelope,
  partialJsonField,
  partialJsonFieldLineCount,
  resolveActiveUserRow,
  streamingDiffCounts,
  streamingDiffRows,
  turnDurationMs,
  turnSpeed,
  turnTimingBreakdown,
  userMessageIsLong,
} from "../app/conversation";
import type { ChatItem, ToolItem, TurnState } from "../app/protocol";
import {
  advanceSmoothStream,
  applyTrailingFadeToDocument,
  createInitialSmoothStreamState,
  hexWithAlpha,
} from "../../../packages/client-core/smooth-stream";
import { setLanguagePreference } from "../app/i18n";

const turn: TurnState = {
  id: "turn-1",
  status: "done",
  startedAt: 0,
  durationMs: 2400,
  stats: {
    input: 100,
    cache_read: 300,
    output: 200,
    duration_ms: 2400,
    api_ms: 2000,
    ttft_ms: 500,
    ttft_steps: 1,
    api_steps: 1,
    tool_ms: 300,
    user_wait_ms: 0,
    tool_exec_ms: 0,
    tool_wall_ms: 0,
    compact_ms: 0,
    hook_ms: 0,
    review_ms: 0,
    overhead_ms: 0,
    ended_at_ms: 2400,
  },
  changes: [{ path: "src/a.ts", unified_diff: "", additions: 3, deletions: 1 }],
  hooks: [],
};

const items: ChatItem[] = [
  { kind: "user", id: "u1", text: "hello", files: [], imageNums: [], sentAtMs: 1 },
  { kind: "reasoning", id: "r1", text: "think", streaming: false, turnId: "turn-1" },
  {
    kind: "tool",
    id: "call-1",
    tool: "Read",
    summary: "src/a.ts",
    detail: "{}",
    output: "1\tone",
    status: "done",
    turnId: "turn-1",
  },
  { kind: "markdown", id: "m1", text: "intermediate", streaming: false, turnId: "turn-1" },
  { kind: "markdown", id: "m2", text: "final", streaming: false, turnId: "turn-1" },
];

test("folds a finished turn around its final answer and restores work on demand", () => {
  const collapsed = buildConversationRows(items, [turn]);
  expect(collapsed.map((row) => row.type)).toEqual(["item", "work", "item", "changes", "actions"]);
  expect(collapsed[1].type).toBe("work");
  if (collapsed[1].type === "work") {
    expect(collapsed[1].items.map((item) => item.id)).toEqual(["r1", "call-1", "m1"]);
  }
  expect(collapsed[2].type).toBe("item");
  if (collapsed[2].type === "item") expect(collapsed[2].item.id).toBe("m2");

  const expanded = buildConversationRows(items, [turn]);
  expect(expanded.map((row) => row.type)).toEqual(collapsed.map((row) => row.type));
  if (expanded[1].type === "work") {
    expect(expanded[1].items.map((item) => item.id)).toEqual(["r1", "call-1", "m1"]);
  }
});

test("folds a background notification that arrives mid-turn into the work row", () => {
  const notification: ChatItem = {
    kind: "notification",
    id: "n1",
    sentAtMs: 2,
    notifications: [{
      id: "tn1",
      source: {
        kind: "background_job",
        task_id: "task-1",
        job_kind: "shell",
      },
      status: "completed",
      severity: "info",
      description: "command finished",
      title: "command finished",
      body: "",
      output: null,
    }],
  };
  const withNotification = [items[0], items[1], items[2], notification, items[3], items[4]];
  const rows = buildConversationRows(withNotification, [turn]);
  expect(rows.map((row) => row.type)).toEqual(["item", "work", "item", "changes", "actions"]);
  if (rows[1].type === "work") {
    expect(rows[1].items.map((item) => item.id)).toEqual(["r1", "call-1", "n1", "m1"]);
  }
  if (rows[2].type === "item") expect(rows[2].item.id).toBe("m2");

  const flat = flattenConversationRows(withNotification, [turn], () => false);
  expect(flat.map((row) => row.type)).toEqual(["item", "work", "item", "changes", "actions"]);
});

test("groups consecutive activity while preserving body and single tools", () => {
  const grouped = groupConversationActivity(items);
  expect(grouped.map((row) => row.type)).toEqual(["item", "activity", "item", "item"]);
  expect(grouped[1].id).toBe("activity-r1");
  if (grouped[1].type === "activity") {
    expect(grouped[1].items.map((item) => item.id)).toEqual(["r1", "call-1"]);
  }

  const call = items[2] as Extract<ChatItem, { kind: "tool" }>;
  const appended = groupConversationActivity([items[0], items[1], call, { ...call, id: "call-2" }]);
  expect(appended.map((row) => row.type)).toEqual(["item", "activity"]);
  expect(appended[1].id).toBe(grouped[1].id);
  expect(groupConversationActivity([call, items[3]]).map((row) => row.type)).toEqual(["item", "item"]);
});

test("summarizes activity categories and failures in both locales", () => {
  const call = items[2] as Extract<ChatItem, { kind: "tool" }>;
  const activityItems: ChatItem[] = [
    items[1],
    { kind: "reasoning", id: "r-live", text: "think", streaming: true },
    { ...call, id: "grep-1", tool: "Grep" },
    { ...call, id: "grep-2", tool: "Grep", status: "error" },
    { ...call, id: "glob-1", tool: "Glob" },
    { ...call, id: "bash-1", tool: "Bash" },
    { ...call, id: "pending-1", tool: "Bash", status: "input" },
    { ...call, id: "web-1", tool: "WebSearch", status: "error" },
    call,
  ];
  try {
    setLanguagePreference("en");
    expect(activitySummary(activityItems)).toBe("Searched 2 patterns (1 failure) · Found files 1 time · Ran 1 command · Searched the web 1 time (1 failure) · Thought 1 time · Used 1 tool");
    setLanguagePreference("zh-CN");
    expect(activitySummary(activityItems)).toBe("搜索了 2 个模式（1 失败） · 找了 1 次文件 · 运行了 1 条命令 · 网络搜索了 1 次（1 失败） · 思考了 1 次 · 执行了 1 次工具调用");
  } finally {
    setLanguagePreference("system");
  }
});

test("keeps row identity while Markdown streams and releases it when the text settles", () => {
  const runningTurn: TurnState = { ...turn, status: "running" };
  const before = buildConversationRows(items, [runningTurn]);
  const streamed = items.map((item) => item.id === "m2" && item.kind === "markdown"
    ? { ...item, text: `${item.text} with more` }
    : item);
  expect(conversationRowsEqual(before, buildConversationRows(streamed, [runningTurn]))).toBe(true);
  const settled = streamed.map((item) => item.id === "m2" && item.kind === "markdown"
    ? { ...item, streaming: true }
    : item);
  expect(conversationRowsEqual(before, buildConversationRows(settled, [runningTurn]))).toBe(false);
});

test("unwraps CallTool targets (even with nested name keys) and keeps interactive & visual tools outside folds", () => {
  const renderCall: ChatItem = {
    kind: "tool",
    id: "t-render",
    turnId: "turn-1",
    tool: "CallTool",
    summary: "RenderUi · {\"title\":\"Demo\"}",
    detail: JSON.stringify({
      arguments: {
        components: [{ id: "btn", action: { event: { name: "next_step" } } }],
        title: "Demo",
      },
      name: "RenderUi",
    }),
    output: "{\"kind\":\"pig.a2ui.v1\",\"title\":\"Demo\",\"surfaceId\":\"main\",\"messages\":[]}",
    status: "done",
  };
  expect(effectiveToolName(renderCall)).toBe("RenderUi");
  expect(
    effectiveToolName({
      tool: "CallTool",
      summary: "RenderUi · {\"components\":...",
      detail: "{\"arguments\":{\"components\":[{\"action\":{\"event\":{\"name\":\"next_step\"",
    }),
  ).toBe("RenderUi");
  expect(effectiveToolName({ tool: "CallTool", summary: "mcp__docs__search · {}", detail: "" })).toBe("mcp__docs__search");
  expect(effectiveToolName({ tool: "Read", summary: "a.ts", detail: "" })).toBe("Read");

  const earlierRender: ChatItem = {
    ...renderCall,
    id: "t-render-old",
  };
  const earlierShot: ChatItem = {
    kind: "tool",
    id: "t-shot-old",
    turnId: "turn-1",
    tool: "Browser",
    summary: "screenshot",
    detail: "{\"action\":\"screenshot\"}",
    output: "Captured page",
    imageNums: [1],
    status: "done",
  };
  const screenshotCall: ChatItem = {
    kind: "tool",
    id: "t-shot",
    turnId: "turn-1",
    tool: "Desktop",
    summary: "screenshot",
    detail: "{\"action\":\"screenshot\"}",
    output: "Captured screen",
    imageNums: [2],
    status: "done",
  };

  const rows = buildConversationRows(
    [
      items[0],
      items[1],
      earlierRender,
      earlierShot,
      renderCall,
      screenshotCall,
      items[3],
    ],
    [turn],
    { isProminentTool: (tool) => effectiveToolName(tool) === "RenderUi" },
  );
  expect(rows.map((row) => row.type)).toEqual(["item", "work", "item", "item", "item", "changes", "actions"]);
  expect(rows[1].type === "work" && rows[1].items.map((entry) => entry.id)).toEqual(["r1", "t-render-old", "t-shot-old"]);
  expect(rows[2].type === "item" && rows[2].item.id).toBe("t-render");
  expect(rows[3].type === "item" && rows[3].item.id).toBe("t-shot");
});

test("keeps intermediate replies visible with single-layer tool groups in timeline turnFoldMode", () => {
  const toolA1: ChatItem = {
    kind: "tool",
    id: "ta1",
    turnId: "turn-1",
    tool: "Read",
    summary: "a.ts",
    detail: "",
    output: "ok",
    status: "done",
  };
  const toolA2: ChatItem = {
    kind: "tool",
    id: "ta2",
    turnId: "turn-1",
    tool: "Grep",
    summary: "needle",
    detail: "",
    output: "ok",
    status: "done",
  };
  const reply1: ChatItem = {
    kind: "markdown",
    id: "m1",
    turnId: "turn-1",
    text: "Intermediate analysis",
    streaming: false,
  };
  const oldRender: ChatItem = {
    kind: "tool",
    id: "tr1",
    turnId: "turn-1",
    tool: "CallTool",
    summary: "RenderUi",
    detail: "{\"name\":\"RenderUi\"}",
    output: "{}",
    status: "done",
  };
  const latestRender: ChatItem = {
    ...oldRender,
    id: "tr2",
  };
  const toolB1: ChatItem = {
    kind: "tool",
    id: "tb1",
    turnId: "turn-1",
    tool: "ExecCommand",
    summary: "test",
    detail: "",
    output: "pass",
    status: "done",
  };
  const reply2: ChatItem = {
    kind: "markdown",
    id: "m2",
    turnId: "turn-1",
    text: "Final summary",
    streaming: false,
  };

  const turnItems = [items[0], toolA1, toolA2, reply1, oldRender, toolB1, latestRender, reply2];
  const opts = { isProminentTool: (tool: ToolItem) => effectiveToolName(tool) === "RenderUi" };

  // Default compact mode folds intermediate reply and tools into one work row.
  const compactRows = buildConversationRows(turnItems, [turn], { ...opts, turnFoldMode: "compact" });
  expect(compactRows.map((row) => row.type)).toEqual(["item", "work", "item", "item", "changes", "actions"]);
  expect(compactRows[1].type === "work" && compactRows[1].items.map((entry) => entry.id)).toEqual(["ta1", "ta2", "m1", "tr1", "tb1"]);
  expect(compactRows[2].type === "item" && compactRows[2].item.id).toBe("tr2");
  expect(compactRows[3].type === "item" && compactRows[3].item.id).toBe("m2");

  // Timeline mode keeps both markdown replies outside, with single-layer activity groups and deduplicated prominent UI tools.
  const timelineRows = buildConversationRows(turnItems, [turn], { ...opts, turnFoldMode: "timeline" });
  expect(timelineRows.map((row) => row.type)).toEqual(["item", "activity", "item", "activity", "item", "item", "changes", "actions"]);
  expect(timelineRows[1].type === "activity" && timelineRows[1].items.map((entry) => entry.id)).toEqual(["ta1", "ta2"]);
  expect(timelineRows[2].type === "item" && timelineRows[2].item.id).toBe("m1");
  expect(timelineRows[3].type === "activity" && timelineRows[3].items.map((entry) => entry.id)).toEqual(["tr1", "tb1"]);
  expect(timelineRows[4].type === "item" && timelineRows[4].item.id).toBe("tr2");
  expect(timelineRows[5].type === "item" && timelineRows[5].item.id).toBe("m2");
});

test("maps tool names and active turn states to semantic thinking orb variants", () => {
  expect(orbVariantForTool("Grep")).toBe("searching");
  expect(orbVariantForTool("Edit")).toBe("composing");
  expect(orbVariantForTool("AgentSwarm")).toBe("weaving");
  expect(orbVariantForTool("Browser")).toBe("connecting");
  expect(orbVariantForTool("ExecCommand")).toBe("working");
  expect(orbVariantForActiveTurn([
    { kind: "reasoning", id: "r1", turnId: "t1", text: "thinking", streaming: true },
  ])).toBe("solving");
  expect(orbVariantForActiveTurn([
    { kind: "tool", id: "t1", turnId: "t1", tool: "Read", summary: "a.ts", detail: "", output: "", status: "running" },
  ])).toBe("searching");
  expect(orbVariantForActiveTurn([
    { kind: "markdown", id: "m1", turnId: "t1", text: "writing", streaming: true },
  ])).toBe("composing");
});

test("parses A2UI action reply envelopes into structured fields", () => {
  const parsed = parseUiActionEnvelope(
    "[A2UI Action: demo_submit]\n```json\n{\n  \"ui\": \"交互 UI 演示\",\n  \"action\": \"demo_submit\",\n  \"context\": { \"theme\": \"dark\", \"level\": 5, \"subscribe\": true, \"name\": \"\" }\n}\n```",
  );
  expect(parsed).not.toBeNull();
  expect(parsed?.ui).toBe("交互 UI 演示");
  expect(parsed?.action).toBe("demo_submit");
  expect(parsed?.fields).toEqual([
    { key: "theme", value: "dark" },
    { key: "level", value: "5" },
    { key: "subscribe", value: "true" },
    { key: "name", value: "" },
  ]);
  expect(parseUiActionEnvelope("hello world")).toBeNull();
});

test("parses numbered Read output and preserves trailing notes", () => {
  expect(parseReadOutput("8\tconst a = 1;\n9\t\n[truncated]")).toEqual({
    lines: [
      { number: 8, text: "const a = 1;" },
      { number: 9, text: "" },
    ],
    notes: ["[truncated]"],
  });
  expect(parseReadOutput("(File unchanged)")).toBeNull();
});

test("parses Grep content and count rows without splitting Windows drive letters", () => {
  expect(parseSearchOutput("Grep", "C:/work/src/a.ts:42: const needle = true;\nsrc/b.ts:3")).toEqual({
    rows: [
      { path: "C:/work/src/a.ts", line: 42, content: "const needle = true;" },
      { path: "src/b.ts", content: "3" },
    ],
    notes: [],
  });
});

test("resolves replay durations from stats without inventing unknown durations", () => {
  expect(turnDurationMs({ ...turn, durationMs: 0, stats: { ...turn.stats!, duration_ms: 33000 } })).toBe(33000);
  expect(turnDurationMs({ ...turn, durationMs: 2400, stats: null })).toBe(2400);
  expect(turnDurationMs({ ...turn, durationMs: 0, stats: null })).toBe(0);
  expect(turnDurationMs({ ...turn, durationMs: 2400, stats: { ...turn.stats!, duration_ms: 0 } })).toBe(2400);
  expect(turnDurationMs(undefined)).toBeUndefined();
});

test("calculates decode speed from provider timing rather than character estimates", () => {
  expect(Math.abs(turnSpeed(turn.stats!)! - 200 / 1.5) < 0.0001).toBe(true);
  expect(turnSpeed({ ...turn.stats!, ttft_ms: 0 })).toBeNull();
});

test("formats critical-path timing and preserves the legacy tool-time fallback", () => {
  expect(turnTimingBreakdown(turn.stats!)).toEqual([
    { key: "turn.model_time", value: 2000 },
    { key: "turn.tool_time", value: 300 },
  ]);
  expect(turnTimingBreakdown({
    ...turn.stats!,
    user_wait_ms: 100,
    tool_exec_ms: 150,
    tool_wall_ms: 200,
    compact_ms: 0,
    hook_ms: 20,
    review_ms: 30,
    overhead_ms: 20,
  })).toEqual([
    { key: "turn.model_time", value: 2000 },
    { key: "turn.tool_exec", value: 150 },
    { key: "turn.tool_wall", value: 200 },
    { key: "turn.user_wait", value: 100 },
    { key: "turn.review", value: 30 },
    { key: "turn.hook_time", value: 20 },
    { key: "turn.overhead", value: 20 },
  ]);
});

test("formats compact tokens and wall-clock stamps like the original turn actions", () => {
  expect(formatTokens(999)).toBe("999");
  expect(formatTokens(1000)).toBe("1K");
  expect(formatTokens(12400)).toBe("12.4K");
  expect(formatTokens(42500)).toBe("42.5K");
  expect(formatTokens(1000000)).toBe("1M");
  expect(formatTokens(1250000)).toBe("1.3M");
  expect(formatTokens(1000000000)).toBe("1B");
  expect(formatTokens(1250000000)).toBe("1.3B");
  const now = new Date(2026, 10, 2, 13, 15).getTime();
  expect(formatClock(now, now)).toBe("13:15");
  expect(formatClock(new Date(2026, 9, 29, 16, 27).getTime(), now)).toBe("10-29 16:27");
  expect(formatClock(0, now)).toBe("");
});

test("splits file and image mentions and identifies long user bubbles", () => {
  expect(mentionSegments("read @src/a.ts and Image 2", ["src/a.ts"], 2)).toEqual([
    { type: "text", text: "read " },
    { type: "file", text: "src/a.ts" },
    { type: "text", text: " and " },
    { type: "image", text: "Image 2", index: 1 },
  ]);
  expect(userMessageIsLong("one\ntwo\nthree\nfour\nfive\nsix")).toBe(true);
  expect(userMessageIsLong("short")).toBe(false);
});

test("resolves the active turn from the viewport and forces the latest at the tail", () => {
  const users = [0, 4, 8];
  expect(resolveActiveUserRow(users, [4, 5], false)).toBe(1);
  expect(resolveActiveUserRow(users, [0, 4], true)).toBe(2);
  expect(resolveActiveUserRow(users, [5, 6], false)).toBe(1);
  expect(resolveActiveUserRow(users, [1, 2], false)).toBe(0);
  expect(resolveActiveUserRow(users, [], false)).toBeNull();
  expect(resolveActiveUserRow([], [0], false)).toBeNull();
});

function openApp(clipboard?: string) {
  return open("./App.selftest.tsx", {
    network: "live",
    platform: "macos",
    locale: "zh-CN",
    width: 1280,
    height: 800,
    clipboard,
  });
}

test("collapses completed work and keeps turn actions available", async () => {
  const app = await openApp();
  await app.type("id:composer-input", "read the mock file");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });
  await app.waitFor("text:/工作了/");
  expect(app.count("label:复制回答")).toBe(1);
  expect(app.texts()).not.toContain("读取");

  await app.press("text:/工作了/");
  await app.press("text:/执行了 1 次工具调用/");
  await app.waitFor("读取");
});

test("keeps stop and send as separate controls during a running turn", async () => {
  const app = await openApp();
  app.onDialog(() => "启用完全访问");
  await app.press("id:exec-mode");
  await app.press("id:exec-mode-full");
  await app.waitFor("id:exec-mode >> text:完全访问");
  await app.type("id:composer-input", "SLOW_BASH_SCENARIO");
  await app.press("id:send-button");
  await app.waitFor("id:stop-button", { timeout: 20000 });
  expect(app.count("id:send-button")).toBe(1);
  await app.press("id:stop-button");
  await app.waitFor("id:stop-button", { state: "gone", timeout: 20000 });
  expect(app.count("id:send-button")).toBe(1);
});

test("pastes an image and sends it as a persisted user attachment", async () => {
  const app = await openApp("describe this image");
  await app.paste("id:composer-input", {
    text: "describe this image",
    files: ["tests/fixtures/pixel.png"],
  });
  await app.waitFor("label:移除图片");
  expect(app.texts()).toContain("describe this image");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });
  await app.waitFor("label:图片 1", { timeout: 20000 });
  expect(app.count("label:移除图片")).toBe(0);
  expect(app.count("id:user-image-badge-user-1-1 >> text:1")).toBe(1);
  await app.press("label:图片 1");
  await app.waitFor("text:图片 1", { timeout: 5000 });
  expect(app.texts()).toContain("图片 1");
});

test("searches and inserts an @ file reference through the real composer", async () => {
  const app = await openApp();
  await app.type("id:composer-input", "@README");
  await app.waitFor("id:mention-0", { timeout: 10000 });
  await app.press("id:mention-0");
  expect(app.texts()).toContain("@README.mock.md");
  expect(app.count("id:composer-chip-icon-file")).toBe(1);
  await app.keyboard.press("backspace");
  expect(app.texts()).toContain("@README.mock.md");
  await app.keyboard.press("backspace");
  expect(app.texts().some((text) => text.includes("@README.mock.md"))).toBe(false);
  expect(app.enabled("id:send-button")).toBe(false);
});

test("opens a Read result in the right-side file tab", async () => {
  const app = await openApp();
  await app.type("id:composer-input", "read the mock file");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });
  await app.waitFor("text:/工作了/");
  await app.press("text:/工作了/");
  await app.press("text:/执行了 1 次工具调用/");
  await app.press("id:read-path");
  await app.waitFor("id:right-tab-file:README.mock.md");
  expect(app.texts()).toContain("README.mock.md");
  expect(app.texts()).toContain("A known file used by the pig-core mock provider for self-testing.");
});

test("materializes Write and Edit previews from incomplete streaming JSON", () => {
  const partial = '{"path":"src/a.ts","old_string":"old\\nline","new_string":"new\\nline\\nsecond';
  expect(partialJsonField(partial, "path")).toBe("src/a.ts");
  expect(partialJsonField(partial, "old_string")).toBe("old\nline");
  expect(streamingDiffRows("Edit", partial)).toEqual([
    { kind: "deleted", text: "old" },
    { kind: "deleted", text: "line" },
    { kind: "added", text: "new" },
    { kind: "added", text: "line" },
    { kind: "added", text: "second" },
  ]);
  expect(streamingDiffCounts("Edit", partial)).toEqual({ additions: 3, deletions: 2 });
  expect(streamingDiffRows("Write", '{"content":"first\\nsecond')).toEqual([
    { kind: "added", text: "first" },
    { kind: "added", text: "second" },
  ]);
  expect(streamingDiffCounts("Write", '{"content":"first\\nsecond')).toEqual({ additions: 2, deletions: 0 });
  expect(streamingDiffRows("Write", '{"path":"src/a.ts"}')).toEqual([]);
  expect(streamingDiffCounts("Write", '{"path":"src/a.ts"}')).toEqual({ additions: 0, deletions: 0 });
  const escaped = '{"content":"a\\\\nb\\u000ac\\n\\"quoted\\"';
  expect(partialJsonField(escaped, "content")).toBe('a\\nb\nc\n"quoted"');
  expect(partialJsonFieldLineCount(escaped, "content")).toBe(3);
  expect(streamingDiffCounts("Write", escaped)).toEqual({ additions: 3, deletions: 0 });
});

test("smooth streaming paces bursts adaptively, preserves surrogate pairs, and snaps on completion", () => {
  // Fresh short initial chunk starts smoothly from 0; already-long mounted text starts fully shown.
  expect(createInitialSmoothStreamState("Hello", true).shown).toBe(0);
  expect(createInitialSmoothStreamState("x".repeat(100), true).shown).toBe(100);
  expect(createInitialSmoothStreamState("Hello", false).shown).toBe(5);

  // Small burst advances steadily frame-by-frame without dumping all at once.
  let state = createInitialSmoothStreamState("", true);
  const burst = "Hello streaming world! 😀✨";
  const step1 = advanceSmoothStream(state, burst, true, 16.67, false);
  expect(step1.active).toBe(true);
  expect(step1.state.shown).toBeGreaterThan(0);
  expect(step1.state.shown).toBeLessThan(burst.length);

  // Surrogate pair guard: stepping onto a high surrogate advances past both code units.
  const emojiText = "ab😀cd";
  const beforeEmoji = { shown: 2, settled: 2, carry: 0, settleCarry: 0, lastTarget: emojiText };
  const emojiStep = advanceSmoothStream(beforeEmoji, emojiText, true, 12, false);
  expect(emojiStep.state.shown).not.toBe(3);

  // Leading edge settles smoothly even while target pauses, then stops active loop.
  let settleState = { shown: 12, settled: 0, carry: 0, settleCarry: 0, lastTarget: "Hello world!" };
  for (let i = 0; i < 40; i += 1) {
    const next = advanceSmoothStream(settleState, "Hello world!", true, 16.67, false);
    settleState = next.state;
    if (!next.active) break;
  }
  expect(settleState.settled).toBe(12);

  // AST trailing fade wraps only the trailing characters in stepped textStyle spans.
  expect(hexWithAlpha("#d4d4d4", 0.5)).toBe("#d4d4d480");
  const faded = applyTrailingFadeToDocument(
    {
      blocks: [
        { type: "paragraph", content: [{ type: "text", text: "Completed block" }] },
        { type: "paragraph", content: [{ type: "text", text: "Hello streaming world" }] },
      ],
    },
    10,
    "#d4d4d4",
  );
  expect(faded.blocks[0]).toEqual({ type: "paragraph", content: [{ type: "text", text: "Completed block" }] });
  const tailBlock = faded.blocks[1];
  expect(tailBlock.type).toBe("paragraph");
  if (tailBlock.type === "paragraph") {
    expect(tailBlock.content[0]).toEqual({ type: "text", text: "Hello strea" });
    expect(tailBlock.content.length).toBeGreaterThan(2);
    expect(tailBlock.content[tailBlock.content.length - 1].type).toBe("textStyle");
  }

  // Ending streaming or enabling reducedMotion snaps immediately to full text.
  const finished = advanceSmoothStream(step1.state, burst, false, 16.67, false);
  expect(finished.active).toBe(false);
  expect(finished.state.shown).toBe(burst.length);
  expect(finished.state.settled).toBe(burst.length);

  const reduced = advanceSmoothStream(step1.state, burst, true, 16.67, true);
  expect(reduced.active).toBe(false);
  expect(reduced.state.shown).toBe(burst.length);
  expect(reduced.state.settled).toBe(burst.length);
});

test("searches within the transcript", async () => {
  const app = await openApp();
  await app.type("id:composer-input", "read the mock file");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });
  await app.waitFor("text:/工作了/");
  await app.type("id:composer-input", "read the mock file again");
  await app.press("id:send-button");
  await app.waitFor("label:跳转到回合 2", { timeout: 20000 });
  await app.waitUntil(() => app.count("label:复制回答") === 2);

  expect(app.count("label:跳转到回合 1")).toBe(1);
  expect(app.count("label:跳转到回合 2")).toBe(1);
  await app.press("label:跳转到回合 1");
  await app.keyboard.press("mod+f");
  await app.waitFor("id:thread-search-input");
  await app.type("id:thread-search-input", "Conclusion");
  expect(app.texts()).toContain("1/2");
  await app.keyboard.press("enter");
  expect(app.texts()).toContain("2/2");
  await app.press("label:关闭搜索");
  expect(app.count("id:thread-search-input")).toBe(0);
});

test("copies and recalls the latest user message through the original action controls", async () => {
  const app = await openApp();
  await app.type("id:composer-input", "read the mock file");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });
  await app.waitFor("label:复制回答");
  await app.hover("text:read the mock file");
  await app.press("label:复制用户消息");
  await app.waitUntil(() => app.clipboard() === "read the mock file");
  await app.press("label:撤回并编辑");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { state: "gone" });
  expect(app.texts()).toContain("read the mock file");
  expect(app.count("label:撤回并编辑")).toBe(0);
});
