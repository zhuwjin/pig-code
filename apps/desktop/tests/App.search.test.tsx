import { expect, open, test } from "nsh/test";
import {
  buildBotSearchResults,
  buildSearchResults,
  buildUnifiedSearchResults,
  nextBotSearchTab,
  nextSearchSelection,
  nextSearchTab,
  nextUnifiedSearchTab,
} from "../app/components/search-popup";
import type { BotProfile, SessionMeta, TeamChannel, TeamThread, WorkspaceMeta } from "../app/protocol";

const ALPHA = "C:/work/alpha";
const BETA = "C:/work/beta";

function session(id: string, title: string, updatedAt: number, cwd = ALPHA, archived = false): SessionMeta {
  return {
    id,
    title,
    cwd,
    created_at: updatedAt,
    updated_at: updatedAt,
    pinned: false,
    archived,
  };
}

const workspaces: WorkspaceMeta[] = [
  { path: ALPHA, added_at: 1, alias: "Alpha Team", hidden: false },
  { path: BETA, added_at: 2, hidden: false },
];

test("cycles search scopes and wraps the selected result", () => {
  expect(nextSearchTab("all", 1)).toBe("workspaces");
  expect(nextSearchTab("sessions", 1)).toBe("all");
  expect(nextSearchTab("all", -1)).toBe("sessions");
  expect(nextSearchSelection(0, -1, 2)).toBe(1);
  expect(nextUnifiedSearchTab("all", 1)).toBe("actions");
  expect(nextUnifiedSearchTab("actions", 1)).toBe("workspaces");
  expect(nextUnifiedSearchTab("messages", 1)).toBe("all");
});

test("buildUnifiedSearchResults aggregates workspaces, sessions, tasks, bots, and channels", () => {
  const results = buildUnifiedSearchResults({
    query: "release",
    tab: "all",
    cwd: ALPHA,
    sessions: [session("s1", "Release prep", 100)],
    workspaces,
    tasks: [
      {
        task_id: "t-rel",
        channel_id: "",
        number: 7,
        title: "Verify release checklist",
        description: "",
        status: "in_review",
        workspace_cwd: ALPHA,
        created_at_ms: 100,
        updated_at_ms: 200,
      },
    ],
    bots: [
      {
        bot_id: "release-bot",
        name: "Release Bot",
        description: "Handles releases",
        system_prompt: "",
        capabilities: { session_dispatch: true, control_plane: false, mcp: true, skills: true, network: false, browser: false, subagents: false },
        builtin: false,
        created_at_ms: 1,
        updated_at_ms: 1,
      },
    ],
    channels: [],
    threadsByChannel: {},
  });
  expect(results.map((r) => r.kind)).toEqual(["session", "task", "bot"]);
  const tasksOnly = buildUnifiedSearchResults({
    query: "#7",
    tab: "tasks",
    cwd: ALPHA,
    sessions: [],
    workspaces,
    tasks: [
      {
        task_id: "t-rel",
        channel_id: "",
        number: 7,
        title: "Verify release checklist",
        description: "",
        status: "in_review",
        workspace_cwd: ALPHA,
        created_at_ms: 100,
        updated_at_ms: 200,
      },
    ],
    bots: [],
    channels: [],
    threadsByChannel: {},
  });
  expect(tasksOnly.map((r) => r.taskId)).toEqual(["t-rel"]);
  expect(nextSearchSelection(1, 1, 2)).toBe(0);
  expect(nextSearchSelection(0, 1, 0)).toBe(0);
});

test("groups, sorts and deduplicates original-style search results", () => {
  const sessions = [
    session("old", "Project notes", 200),
    session("new", "Release checklist", 300, BETA),
    session("archived", "Release archived", 400, ALPHA, true),
    { ...session("bot-dm", "Release bot notes", 500, ALPHA), bot_id: "pig-coder" },
    { ...session("team-internal", "Release channel hidden", 600, ALPHA), bot_id: "pig-coder", channel_id: "ch-1" },
  ];
  const all = buildSearchResults({ query: "", tab: "all", cwd: ALPHA, sessions, workspaces });
  expect(all.map((result) => result.kind)).toEqual(["workspace", "workspace", "session", "session"]);
  expect(all.filter((result) => result.kind === "workspace").map((result) => result.title)).toEqual(["beta", "Alpha Team"]);
  expect(all.filter((result) => result.kind === "session").map((result) => result.id)).toEqual(["new", "old"]);

  const aliased = buildSearchResults({ query: "alpha team", tab: "workspaces", cwd: ALPHA, sessions, workspaces });
  expect(aliased.map((result) => result.path)).toEqual([ALPHA]);
  const titlesAndContent = buildSearchResults({
    query: "notes",
    tab: "sessions",
    cwd: ALPHA,
    sessions,
    workspaces,
    contentHits: [
      { session_id: "old", before: "duplicate ", hit: "notes", after: "" },
      { session_id: "new", before: "release ", hit: "notes", after: " for later" },
      { session_id: "bot-dm", before: "bot ", hit: "notes", after: " excluded" },
    ],
  });
  expect(titlesAndContent.map((result) => `${result.kind}:${result.id}`)).toEqual(["session:old", "content:new"]);
  expect(titlesAndContent[1].snippet?.after).toBe(" for later");

  const commands = [{ instance: "plugin", title: "Release command", commandId: "release" }];
  expect(buildSearchResults({ query: "release", tab: "all", cwd: ALPHA, sessions, workspaces, commands }).at(-1)?.kind).toBe("command");
  expect(buildSearchResults({ query: "release", tab: "sessions", cwd: ALPHA, sessions, workspaces, commands }).some((result) => result.kind === "command")).toBe(false);
});

test("bot-mode global search builds isolated Bot, channel, topic, DM, and team message results", () => {
  expect(nextBotSearchTab("all", 1)).toBe("bots");
  expect(nextBotSearchTab("messages", 1)).toBe("all");
  expect(nextBotSearchTab("all", -1)).toBe("messages");

  const bots: BotProfile[] = [
    {
      bot_id: "pig-coder",
      name: "Pig Coder",
      description: "Implements features",
      system_prompt: "",
      capabilities: { session_dispatch: true, control_plane: false, mcp: true, skills: true, network: true, browser: false, subagents: false },
      builtin: true,
      created_at_ms: 1,
      updated_at_ms: 1,
    },
    {
      bot_id: "pig-architect",
      name: "Architect",
      description: "Reviews system design",
      system_prompt: "",
      capabilities: { session_dispatch: true, control_plane: true, mcp: true, skills: true, network: true, browser: false, subagents: false },
      builtin: true,
      created_at_ms: 1,
      updated_at_ms: 1,
    },
  ];
  const channels: TeamChannel[] = [
    {
      channel_id: "ch-release",
      name: "Release Room",
      description: "Coordinate shipping",
      member_bot_ids: ["pig-coder", "pig-architect"],
      workspaces: [],
      shared_memory_scope: "ch-release",
      max_mention_hops: 2,
      max_turns_per_trigger: 4,
      created_at_ms: 10,
      updated_at_ms: 20,
    },
  ];
  const threadsByChannel: Record<string, TeamThread[]> = {
    "ch-release": [
      { thread_id: "thr-hotfix", channel_id: "ch-release", title: "Hotfix v2", created_at_ms: 15, updated_at_ms: 25 },
    ],
  };
  const sessions: SessionMeta[] = [
    session("proj-only", "Hotfix project session", 900, ALPHA),
    { ...session("bot-main", "Architecture notes", 800, ""), bot_id: "pig-architect" },
    { ...session("bot-hidden", "Internal channel session", 850, ""), bot_id: "pig-coder", channel_id: "ch-release" },
  ];

  const all = buildBotSearchResults({
    query: "",
    tab: "all",
    bots,
    sessions,
    channels,
    threadsByChannel,
  });
  expect(all.map((r) => r.kind)).toEqual(["bot", "bot", "channel", "bot_session"]);
  expect(all.some((r) => r.id.includes("proj-only") || r.id.includes("bot-hidden"))).toBe(false);

  const channelsTab = buildBotSearchResults({
    query: "",
    tab: "channels",
    bots,
    sessions,
    channels,
    threadsByChannel,
  });
  expect(channelsTab.map((r) => r.kind)).toEqual(["channel", "thread"]);

  const messagesTab = buildBotSearchResults({
    query: "beacon",
    tab: "messages",
    bots,
    sessions,
    channels,
    threadsByChannel,
    contentHits: [
      { session_id: "proj-only", before: "ignored ", hit: "beacon", after: "" },
      { session_id: "bot-main", before: "dm ", hit: "beacon", after: " found" },
    ],
    teamHits: [
      {
        message_id: "tmsg-1",
        channel_id: "ch-release",
        thread_id: "thr-hotfix",
        sender_kind: "bot",
        sender_id: "pig-coder",
        sender_name: "Pig Coder",
        before: "ship ",
        hit: "beacon",
        after: " now",
        created_at_ms: 30,
      },
    ],
  });
  expect(messagesTab.map((r) => r.kind)).toEqual(["bot_content", "team_content"]);
  expect(messagesTab[1].title).toBe("Release Room · Hotfix v2");
  expect(messagesTab[1].threadId).toBe("thr-hotfix");
});

test("restores search filters, grouped metadata and conversation-content results", async () => {
  const app = await open("./App.selftest.tsx", {
    network: "live",
    platform: "macos",
    locale: "zh-CN",
    width: 1280,
    height: 800,
  });
  await app.type("id:composer-input", "read the mock file");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });
  await app.waitFor("id:session-list >> text:auto-title selftest", { timeout: 10000 });

  await app.press("id:open-search");
  await app.waitFor("id:global-search-input");
  expect(app.count("id:search-tab-all")).toBe(1);
  expect(app.count("id:search-tab-workspaces")).toBe(1);
  expect(app.count("id:search-tab-sessions")).toBe(1);
  expect(app.count("id:search-key-hints")).toBe(1);
  await app.waitFor("text:工作区 1");
  await app.waitFor("text:会话 1");
  await app.waitFor("id:global-search-results >> text:workspace · 刚刚");

  await app.keyboard.press("tab");
  expect(app.count("id:search-action-header")).toBe(1);
  expect(app.count("id:search-workspace-header")).toBe(0);
  await app.keyboard.press("tab");
  expect(app.count("id:search-workspace-header")).toBe(1);
  expect(app.count("id:search-session-header")).toBe(0);
  await app.keyboard.press("tab");
  expect(app.count("id:search-workspace-header")).toBe(0);
  expect(app.count("id:search-session-header")).toBe(1);
  await app.keyboard.press("shift+tab");
  expect(app.count("id:search-workspace-header")).toBe(1);
  await app.keyboard.press("shift+tab");
  expect(app.count("id:search-action-header")).toBe(1);
  await app.keyboard.press("shift+tab");
  await app.waitFor("id:search-session-header");

  await app.type("id:global-search-input", "MOCK_REPLY_OK");
  await app.waitFor("id:search-content-header", { timeout: 10000 });
  expect(app.count("id:search-session-header")).toBe(0);
  await app.waitFor("id:global-search-results >> text:MOCK_REPLY_OK");
  await app.press("id:search-session-0");
  expect(app.count("id:global-search-input")).toBe(0);
});

test("unifies Project, Task, Bot, and Team global search end-to-end", async () => {
  const app = await open("./App.selftest.tsx", {
    network: "live",
    platform: "macos",
    locale: "zh-CN",
    width: 1280,
    height: 800,
  });

  // 1. Create a Bot DM message and a Team Channel message directly from the unified sidebar.
  await app.waitFor("id:sidebar-bot-pig-architect", { timeout: 10000 });
  await app.press("id:sidebar-bot-pig-architect");
  await app.waitFor("id:bot-thread-main", { timeout: 10000 });
  await app.type("id:composer-input", "bot_isolated_needle_99");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });

  await app.press("id:sidebar-create-channel");
  await app.waitFor("id:team-create-dialog", { timeout: 10000 });
  await app.waitFor("id:team-create-member-pig-architect", { timeout: 10000 });
  await app.type("id:team-create-name", "Search War Room");
  await app.press("id:team-create-submit");
  await app.waitFor("id:team-create-dialog", { state: "gone", timeout: 10000 });
  await app.waitFor("id:team-workspace", { timeout: 10000 });
  await app.press("id:team-mention-chip-pig-architect");
  await app.type("id:team-composer-input", "team_channel_beacon_88");
  await app.press("id:team-composer-send");
  await app.waitFor("id:team-msg-from-pig-architect", { timeout: 25000 });

  // 2. Open Unified Global Search: shows Workspaces, Sessions, Tasks, Bots, and Messages tabs together.
  await app.press("id:open-search");
  await app.waitFor("id:global-search-input", { timeout: 10000 });
  expect(app.count("id:search-tab-workspaces")).toBe(1);
  expect(app.count("id:search-tab-sessions")).toBe(1);
  expect(app.count("id:search-tab-tasks")).toBe(1);
  expect(app.count("id:search-tab-bots")).toBe(1);
  expect(app.count("id:search-tab-messages")).toBe(1);
  expect(app.texts()).toContain("Search War Room");

  // Searching team message content finds the channel message hit.
  await app.type("id:global-search-input", "team_channel_beacon_88");
  await app.waitFor("id:search-team_content-header", { timeout: 10000 });
  await app.press("id:global-search-clear");

  // Searching Bot DM content finds the Bot DM hit and opens that Bot conversation on press.
  await app.type("id:global-search-input", "bot_isolated_needle_99");
  await app.waitFor("id:search-bot_content-header", { timeout: 10000 });
  await app.press("id:search-bot_content-0");
  await app.waitFor("id:global-search-dialog", { state: "gone", timeout: 10000 });
  await app.waitFor("id:bot-thread-main", { timeout: 10000 });

  // 3. Even after returning to a new Project task, Global Search still finds Bot/Channel items in one unified view.
  await app.keyboard.press("mod+n");
  await app.press("id:open-search");
  await app.waitFor("id:global-search-input", { timeout: 10000 });
  await app.type("id:global-search-input", "bot_isolated_needle_99");
  await app.waitFor("id:search-bot_content-header", { timeout: 10000 });
});
