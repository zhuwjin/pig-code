import { mount, View } from "nsh";
import { TeamWorkspace } from "../app/components/team-workspace";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import type { BotProfile, TeamChannel, TeamMessage, TeamStreamUpdate } from "../app/protocol";

const store = new AgentStore(true);
const themeStore = new ThemeStore();

const channel: TeamChannel = {
  channel_id: "ch-process",
  name: "Release Room",
  description: "Process visualization fixture",
  member_bot_ids: ["pig-coder", "pig-architect"],
  lead_bot_id: "pig-architect",
  workspaces: [],
  shared_memory_scope: "ch-process",
  max_mention_hops: 2,
  max_turns_per_trigger: 4,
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
    capabilities: {
      session_dispatch: true,
      control_plane: false,
      mcp: true,
      skills: true,
      network: true,
      browser: false,
      subagents: true,
    },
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
    capabilities: {
      session_dispatch: true,
      control_plane: true,
      mcp: true,
      skills: true,
      network: true,
      browser: false,
      subagents: true,
    },
    builtin: true,
    created_at_ms: 0,
    updated_at_ms: 0,
  },
];

const messages: TeamMessage[] = [
  {
    message_id: "tmsg-human-1",
    channel_id: channel.channel_id,
    thread_id: null,
    sender_kind: "human",
    sender_id: "user",
    sender_name: "User",
    content: "@pig-coder run cargo check and verify config",
    mentions: ["pig-coder"],
    reply_to_message_id: null,
    assignment_id: null,
    hop: 0,
    created_at_ms: 1700000001000,
  },
  {
    message_id: "tmsg-bot-1",
    channel_id: channel.channel_id,
    thread_id: null,
    sender_kind: "bot",
    sender_id: "pig-coder",
    sender_name: "Pig Coder",
    content: "Build is green, though `missing.toml` was not found.",
    mentions: ["pig-architect"],
    reply_to_message_id: null,
    assignment_id: "asgn-1",
    hop: 0,
    duration_ms: 3400,
    steps: [
      {
        id: "r1",
        kind: "reasoning",
        detail: "First run cargo check, then inspect missing.toml.",
        status: "done",
        duration_ms: 1100,
      },
      {
        id: "t1",
        kind: "tool",
        tool: "ExecCommand",
        summary: "cargo check --workspace",
        detail: "{\"command\":\"cargo check --workspace\"}",
        output: "Finished `dev` profile in 1.2s",
        status: "done",
        duration_ms: 1200,
      },
      {
        id: "t2",
        kind: "tool",
        tool: "Read",
        summary: "missing.toml",
        detail: "{\"path\":\"missing.toml\"}",
        output: "No such file or directory: missing.toml",
        status: "error",
        duration_ms: 50,
      },
    ],
    created_at_ms: 1700000005000,
  },
  {
    message_id: "tmsg-bot-chat-only",
    channel_id: channel.channel_id,
    thread_id: null,
    sender_kind: "bot",
    sender_id: "pig-architect",
    sender_name: "Architect",
    content: "Sounds good, let's proceed with that approach.",
    mentions: [],
    reply_to_message_id: null,
    assignment_id: "asgn-2",
    hop: 0,
    duration_ms: 900,
    steps: [
      {
        id: "r-only",
        kind: "reasoning",
        detail: "Pure conversational reply with zero tool calls.",
        status: "done",
        duration_ms: 400,
      },
    ],
    created_at_ms: 1700000006000,
  },
];

const liveStream: TeamStreamUpdate = {
  channel_id: channel.channel_id,
  thread_id: null,
  bot_id: "pig-architect",
  bot_name: "Architect",
  session_id: "sess-arch-1",
  running: true,
  text: "",
  tool_status: "Grep · team_process",
  started_at_ms: Date.now() - 2500,
  steps: [
    {
      id: "live-r1",
      kind: "reasoning",
      detail: "Reviewing coder output before replying.",
      status: "done",
      duration_ms: 900,
    },
    {
      id: "live-t1",
      kind: "tool",
      tool: "Grep",
      summary: "team_process",
      detail: "{\"pattern\":\"team_process\"}",
      output: "",
      status: "running",
    },
  ],
};

const roomKey = store.teamRoomKey(channel.channel_id, null);
store.bots.set(bots);
store.teamChannels.set([channel]);
store.activeTeamChannelId.set(channel.channel_id);
store.activeTeamThreadId.set(null);
store.teamMessages.set({ [roomKey]: messages });
store.teamStreams.set({ [roomKey]: liveStream });

mount(() => (
  <View class="h-[720px] w-[900px] bg-background">
    <TeamWorkspace store={store} themeStore={themeStore} channel={channel} />
  </View>
));
