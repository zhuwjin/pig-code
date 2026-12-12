import { mount, Text, View } from "nsh";
import { TeamChannelPanel, TeamWorkspace } from "../app/components/team-workspace";
import { ToolRow } from "../app/components/tool-card";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import type {
  Assignment,
  AssignmentEvent,
  BotMemoryInspection,
  BotProfile,
  TeamChannel,
  TeamMessage,
  TeamStreamUpdate,
  Task,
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
    capabilities: { session_dispatch: true, control_plane: false, mcp: true, skills: true, network: true, browser: false, subagents: false },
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
    capabilities: { session_dispatch: true, control_plane: true, mcp: true, skills: true, network: true, browser: false, subagents: false },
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
    capabilities: { session_dispatch: true, control_plane: false, mcp: true, skills: true, network: false, browser: false, subagents: false },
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
      {
        id: "task-step-1",
        kind: "tool",
        tool: "TaskUpdate",
        summary: "#3 → in_review",
        detail: JSON.stringify({
          task: "#3",
          status: "in_review",
          result_summary: "Canary rollout script verified on staging.",
        }),
        output: JSON.stringify({
          action: "update",
          channel_id: channel.channel_id,
          task: {
            task_id: "task-3",
            number: 3,
            title: "Prepare rollout script",
            status: "in_review",
            assignee_bot_id: "pig-coder",
            result_summary: "Canary rollout script verified on staging.",
            ready: false,
            waiting_on: [],
          },
          unlocked_tasks: [
            {
              task_id: "task-1",
              number: 1,
              title: "Verify canary metrics",
              assignee_bot_id: "pig-coder",
            },
          ],
        }),
        status: "done",
        duration_ms: 18,
      },
    ],
    created_at_ms: 1700000003000,
  },
  {
    message_id: "tmsg-card-3",
    channel_id: channel.channel_id,
    thread_id: null,
    sender_kind: "system",
    sender_id: "system",
    sender_name: "System",
    content: "Task #3 Ready for review: Prepare rollout script",
    mentions: [],
    reply_to_message_id: null,
    assignment_id: null,
    hop: 0,
    task_card: {
      task_id: "task-3",
      number: 3,
      title: "Prepare rollout script",
      status: "in_review",
      event: "in_review",
      assignee_bot_id: "pig-coder",
      summary: "Canary rollout script verified on staging.",
    },
    created_at_ms: 1700000003500,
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

const initialTasks: Task[] = [
  {
    task_id: "task-1",
    channel_id: channel.channel_id,
    number: 1,
    title: "Verify canary metrics",
    description: "Check error rate after rollout",
    assignee_bot_id: "pig-coder",
    status: "todo",
    depends_on: ["task-3"],
    result_summary: null,
    assignment_id: null,
    created_at_ms: 1700000001000,
    updated_at_ms: 1700000001000,
  },
  {
    task_id: "task-2",
    channel_id: channel.channel_id,
    number: 2,
    title: "Sign off architecture",
    description: "",
    assignee_bot_id: "pig-architect",
    status: "done",
    depends_on: [],
    result_summary: "Approved",
    assignment_id: "asgn-1",
    created_at_ms: 1700000002000,
    updated_at_ms: 1700000002500,
  },
  {
    task_id: "task-3",
    channel_id: channel.channel_id,
    number: 3,
    title: "Prepare rollout script",
    description: "Verify staging dry-run",
    assignee_bot_id: "pig-coder",
    status: "in_review",
    depends_on: [],
    result_summary: "Canary rollout script verified on staging.",
    assignment_id: "asgn-1",
    created_at_ms: 1700000002200,
    updated_at_ms: 1700000002800,
  },
  {
    task_id: "task-4",
    channel_id: channel.channel_id,
    number: 4,
    title: "Cut production release",
    description: "Wait for metrics verification",
    assignee_bot_id: "pig-reviewer",
    status: "todo",
    depends_on: ["task-1"],
    result_summary: null,
    assignment_id: null,
    created_at_ms: 1700000002400,
    updated_at_ms: 1700000002400,
  },
];

const initialAssignments: Assignment[] = [
  {
    assignment_id: "asgn-1",
    kind: "channel_member_turn",
    parent_assignment_id: null,
    channel_id: channel.channel_id,
    device_id: null,
    target_session_id: "sess-coder-1",
    source_bot_id: null,
    target_bot_id: "pig-coder",
    prompt: "Check deployment pipeline",
    status: "completed",
    depth: 0,
    hop: 0,
    has_external_side_effect: false,
    stall_count: 0,
    consecutive_error_count: 0,
    last_error_signature: null,
    summary: "Verified deployment pipeline and recorded shared decision.",
    error: null,
    created_at_ms: 1700000001000,
    updated_at_ms: 1700000002800,
    ended_at_ms: 1700000002800,
  },
  {
    assignment_id: "asgn-2",
    kind: "channel_member_turn",
    parent_assignment_id: "asgn-1",
    channel_id: channel.channel_id,
    device_id: null,
    target_session_id: "sess-arch-ux",
    source_bot_id: "pig-coder",
    target_bot_id: "pig-architect",
    prompt: "Review rollout safety",
    status: "completed",
    depth: 0,
    hop: 1,
    has_external_side_effect: true,
    stall_count: 0,
    consecutive_error_count: 0,
    last_error_signature: null,
    summary: "Tagged release candidate after external git push.",
    error: null,
    created_at_ms: 1700000003000,
    updated_at_ms: 1700000005200,
    ended_at_ms: 1700000005200,
  },
];

const assignmentEventsMap: Record<string, AssignmentEvent[]> = {
  "asgn-2": [
    {
      event_id: "ev-1",
      assignment_id: "asgn-2",
      from_status: null,
      to_status: "queued",
      detail: "Queued channel member turn",
      created_at_ms: 1700000003000,
    },
    {
      event_id: "ev-2",
      assignment_id: "asgn-2",
      from_status: "queued",
      to_status: "running",
      detail: "Started channel member turn",
      created_at_ms: 1700000003100,
    },
    {
      event_id: "ev-3",
      assignment_id: "asgn-2",
      from_status: "running",
      to_status: "completed",
      detail: "External side effect recorded: git push",
      created_at_ms: 1700000005200,
    },
  ],
};

// Stub memory, task, assignment & stop RPCs on the fixture store so UI interactions run deterministically.
let memoryFilesState = [...sharedMem.files];
let tasksState = [...initialTasks];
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
store.loadAllTasks = async () => {
  store.tasks.update((all) => ({ ...all, [channel.channel_id]: [...tasksState] }));
  return [...tasksState];
};
store.loadTaskComments = async () => [];
store.addTaskComment = async (taskId: string, content: string) => ({
  comment_id: `tcmt-${Date.now()}`,
  task_id: taskId,
  channel_id: channel.channel_id,
  author_kind: "human",
  author_id: "user",
  author_name: "User",
  content,
  attachments: [],
  created_at_ms: Date.now(),
});
store.refreshWorktrees = async () => [];
store.agent.dispatchTask = async (params) => {
  const idx = tasksState.findIndex((t) => t.task_id === params.task_id);
  if (idx < 0) return { dispatched: false, error: "not found" };
  const current = tasksState[idx]!;
  const sessionId = (params.resume_existing_session && current.active_session_id)
    ? current.active_session_id
    : `sess-isolated-${current.task_id}`;
  const updated: Task = {
    ...current,
    status: params.keep_status || current.status === "done" || current.status === "cancelled"
      ? current.status
      : "in_progress",
    active_session_id: sessionId,
    updated_at_ms: Date.now(),
  };
  tasksState[idx] = updated;
  store.tasks.update((all) => ({ ...all, [channel.channel_id]: [...tasksState] }));
  return {
    dispatched: true,
    task: updated,
    session_id: sessionId,
    reused_session: Boolean(params.resume_existing_session && current.active_session_id),
    steered: false,
  };
};
store.upsertTask = async (task: Task) => {
  const idx = tasksState.findIndex((t) => t.task_id === task.task_id);
  const nextTask = idx >= 0
    ? task
    : { ...task, number: tasksState.reduce((m, t) => Math.max(m, t.number ?? 0), 0) + 1 };
  if (idx >= 0) tasksState[idx] = nextTask;
  else tasksState.push(nextTask);
  store.tasks.update((all) => ({ ...all, [nextTask.channel_id]: [...tasksState] }));
  return nextTask;
};
store.sendTeamMessage = async (cid: string, content: string) => {
  const room = store.teamRoomKey(cid, null);
  const humanMsg: TeamMessage = {
    message_id: `tmsg-sent-${Date.now()}`,
    channel_id: cid,
    thread_id: null,
    sender_kind: "human",
    sender_id: "user",
    sender_name: "User",
    content,
    mentions: [],
    reply_to_message_id: null,
    assignment_id: null,
    hop: 0,
    created_at_ms: Date.now(),
  };
  store.teamMessages.update((all) => ({ ...all, [room]: [...(all[room] ?? []), humanMsg] }));
  return { human_message: humanMsg, bot_messages: [], assignments: [], queued: true };
};
store.loadTeamAssignments = async (cid: string) => {
  store.teamAssignments.update((all) => ({ ...all, [cid]: initialAssignments }));
  return initialAssignments;
};
store.loadAssignmentEvents = async (assignmentId: string) => {
  const events = assignmentEventsMap[assignmentId] ?? [];
  store.assignmentEvents.update((all) => ({ ...all, [assignmentId]: events }));
  return events;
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
store.tasks.set({ [channel.channel_id]: initialTasks });
store.teamAssignments.set({ [channel.channel_id]: initialAssignments });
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
        <If when={Boolean(store.activeTaskDetailId())}>
          <Text testID="opened-task-detail-id" class="px-4 py-1 text-xs text-primary">
            {`opened:${store.activeTaskDetailId()}`}
          </Text>
        </If>
        <TeamWorkspace store={store} themeStore={themeStore} channel={channel} />
      </View>
      <View class="h-full w-80 border-l border-border">
        <TeamChannelPanel store={store} themeStore={themeStore} channelId={channel.channel_id} />
      </View>
    </View>
  );
}

mount(Fixture);
