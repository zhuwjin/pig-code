import { mount, View } from "nsh";
import { TeamChannelPanel, TeamWorkspace } from "../app/components/team-workspace";
import { ToolRow } from "../app/components/tool-card";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import type {
  BotMemoryInspection,
  BotProfile,
  TeamChannel,
  TeamMessage,
  TeamStreamUpdate,
  ToolItem,
} from "../app/protocol";

const store = new AgentStore(true);
const themeStore = new ThemeStore();

const channel: TeamChannel = {
  channel_id: "ch-ux",
  name: "Team UX Room",
  description: "Team UX & Shared Memory fixture",
  member_bot_ids: ["pig-coder", "pig-architect", "pig-reviewer"],
  lead_bot_id: "pig-architect",
  workspaces: [],
  shared_memory_scope: "team-ch-ux",
  max_mention_hops: 3,
  max_turns_per_trigger: 6,
  created_at_ms: 1700000000000,
  updated_at_ms: 1700000000000,
};

const bots: BotProfile[] = [
  {
    bot_id: "pig-coder",
    name: "Pig Coder",
    description: "General coder",
    avatar: "coder",
    system_prompt: "",
    provider_id: null,
    model_id: null,
    reasoning_level: null,
    allowed_folders: [],
    capabilities: { control_plane: false, mcp: true, skills: true, network: true, browser: false, subagents: true },
    builtin: true,
    created_at_ms: 0,
    updated_at_ms: 0,
  },
  {
    bot_id: "pig-architect",
    name: "Architect",
    description: "System architect",
    avatar: "architect",
    system_prompt: "",
    provider_id: null,
    model_id: null,
    reasoning_level: null,
    allowed_folders: [],
    capabilities: { control_plane: true, mcp: true, skills: true, network: true, browser: false, subagents: true },
    builtin: true,
    created_at_ms: 0,
    updated_at_ms: 0,
  },
  {
    bot_id: "pig-reviewer",
    name: "Reviewer",
    description: "Code reviewer",
    avatar: "reviewer",
    system_prompt: "",
    provider_id: null,
    model_id: null,
    reasoning_level: null,
    allowed_folders: [],
    capabilities: { control_plane: false, mcp: true, skills: true, network: false, browser: false, subagents: false },
    builtin: false,
    created_at_ms: 0,
    updated_at_ms: 0,
  },
];

const messages: TeamMessage[] = [
  {
    message_id: "tmsg-1",
    channel_id: channel.channel_id,
    thread_id: null,
    sender_kind: "human",
    sender_id: "user",
    sender_name: "User",
    content: "Please check deployment pipeline and record decision",
    mentions: ["pig-coder"],
    reply_to_message_id: null,
    assignment_id: null,
    hop: 0,
    created_at_ms: 1700000001000,
  },
  {
    message_id: "tmsg-2",
    channel_id: channel.channel_id,
    thread_id: null,
    sender_kind: "bot",
    sender_id: "pig-coder",
    sender_name: "Pig Coder",
    content: "Deployment pipeline verified. Recorded decision in shared memory.",
    mentions: ["pig-architect"],
    reply_to_message_id: null,
    assignment_id: "asgn-1",
    hop: 0,
    duration_ms: 1800,
    steps: [
      {
        id: "mem-step-1",
        kind: "tool",
        tool: "MemoryUpdate",
        summary: "decisions.md",
        detail: JSON.stringify({
          action: "append",
          scope: "shared",
          topic: "decisions.md",
          text: "Always deploy via blue-green rollout",
        }),
        output: JSON.stringify({
          scope: "shared",
          action: "append",
          file: "decisions.md",
          touched_files: ["decisions.md", "MEMORY.md"],
          removed_count: 0,
          redacted_count: 1,
          archived_entries: 0,
          budget: { lines: 8, max_lines: 200, bytes: 420, max_bytes: 25000, over_budget: false },
        }),
        status: "done",
        duration_ms: 45,
      },
    ],
    created_at_ms: 1700000003000,
  },
];

const liveStream: TeamStreamUpdate = {
  channel_id: channel.channel_id,
  thread_id: null,
  bot_id: "pig-architect",
  bot_name: "Architect",
  session_id: "sess-arch-ux",
  running: true,
  text: "Reviewing deployment architecture...",
  tool_status: null,
  started_at_ms: Date.now() - 1500,
  steps: [],
  queued_bots: ["pig-reviewer"],
  hop: 1,
};

const sharedMem: BotMemoryInspection = {
  bot_id: channel.shared_memory_scope,
  budget: {
    lines: 4,
    max_lines: 200,
    bytes: 180,
    max_bytes: 25000,
    omitted_lines: 0,
    expired_entries: 0,
    over_budget: false,
  },
  files: [
    {
      path: "MEMORY.md",
      content: "# Shared Memory (team-ch-ux)\n- [2026-12-07] Use virtual lists\n",
      updated_at_ms: 1700000001000,
      deleted: false,
    },
    {
      path: "decisions.md",
      content: "# decisions\n- Always deploy via blue-green rollout\n",
      updated_at_ms: 1700000002000,
      deleted: false,
    },
  ],
};

// Stub memory & stop RPCs on the fixture store so UI interactions run deterministically.
let memoryFilesState = [...sharedMem.files];
store.inspectTeamMemory = async (cid: string) => {
  const next: BotMemoryInspection = {
    ...sharedMem,
    files: [...memoryFilesState],
  };
  store.teamMemories.update((all) => ({ ...all, [cid]: next }));
  return next;
};
store.saveTeamMemory = async (cid: string, path: string, content: string) => {
  const hadSecret = content.includes("sk-secret-token");
  const clean = content.replace("sk-secret-token", "[REDACTED]");
  const idx = memoryFilesState.findIndex((f) => f.path === path);
  const nextFile = { path, content: clean, updated_at_ms: Date.now(), deleted: false };
  if (idx >= 0) memoryFilesState[idx] = nextFile;
  else memoryFilesState.push(nextFile);
  await store.inspectTeamMemory(cid);
  return {
    redacted_count: hadSecret ? 1 : 0,
    archived_entries: 0,
    budget: sharedMem.budget,
  };
};
store.deleteTeamMemory = async (cid: string, path: string) => {
  if (path === "MEMORY.md") {
    memoryFilesState = memoryFilesState.map((f) =>
      f.path === "MEMORY.md" ? { ...f, content: "# Shared Memory\n", updated_at_ms: Date.now() } : f,
    );
  } else {
    memoryFilesState = memoryFilesState.filter((f) => f.path !== path);
  }
  await store.inspectTeamMemory(cid);
  return true;
};
store.stopTeamChannel = async () => {
  store.teamStreams.set({});
  return true;
};

store.bots.set(bots);
store.heroBotId.set("pig-coder");
store.teamChannels.set([channel]);
store.activeTeamChannelId.set(channel.channel_id);
store.activeTeamThreadId.set(null);
store.teamMessages.set({ [store.teamRoomKey(channel.channel_id, null)]: messages });
store.teamStreams.set({ [store.teamRoomKey(channel.channel_id, null)]: liveStream });
store.teamMemories.set({ [channel.channel_id]: sharedMem });
store.workMode.set("bot");

const memoryToolItem: ToolItem = {
  kind: "tool",
  id: "tool-mem-1",
  tool: "MemoryUpdate",
  summary: "",
  detail: JSON.stringify({
    action: "append",
    scope: "bot",
    topic: "prefs.md",
    text: "User prefers concise Chinese responses",
  }),
  output: JSON.stringify({
    scope: "bot",
    action: "append",
    file: "prefs.md",
    touched_files: ["prefs.md", "MEMORY.md"],
    removed_count: 0,
    redacted_count: 0,
    archived_entries: 0,
    budget: { lines: 6, max_lines: 200, bytes: 320, max_bytes: 25000, over_budget: false },
  }),
  status: "done",
};

function Fixture() {
  return (
    <View class="h-full w-full flex-row bg-background">
      <View class="min-h-0 min-w-0 flex-1">
        <View class="border-b border-border px-4 py-2">
          <ToolRow store={store} themeStore={themeStore} item={() => memoryToolItem} />
        </View>
        <TeamWorkspace store={store} themeStore={themeStore} channel={channel} />
      </View>
      <View class="h-full w-80 border-l border-border">
        <TeamChannelPanel store={store} themeStore={themeStore} channelId={channel.channel_id} />
      </View>
    </View>
  );
}

mount(Fixture);
