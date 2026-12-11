import { mount, View } from "nsh";
import { TasksWorkspace } from "../app/components/tasks-workspace";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import type {
  BotProfile,
  TeamChannel,
  TeamMessage,
  Task,
  TaskAttachment,
  TaskComment,
} from "../app/protocol";

const store = new AgentStore(true);
const themeStore = new ThemeStore();

const channels: TeamChannel[] = [
  {
    channel_id: "ch-web",
    name: "Frontend Squad",
    description: "Web UI & design polish",
    member_bot_ids: ["pig-coder", "pig-architect"],
    lead_bot_id: "pig-architect",
    workspaces: [],
    shared_memory_scope: "team-ch-web",
    max_mention_hops: 3,
    max_turns_per_trigger: 6,
    created_at_ms: 1700000000000,
    updated_at_ms: 1700000000000,
  },
  {
    channel_id: "ch-ops",
    name: "Release Ops",
    description: "Deployment & monitoring",
    member_bot_ids: ["pig-coder"],
    lead_bot_id: "pig-coder",
    workspaces: [],
    shared_memory_scope: "team-ch-ops",
    max_mention_hops: 2,
    max_turns_per_trigger: 4,
    created_at_ms: 1700000000000,
    updated_at_ms: 1700000000000,
  },
];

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
];

const sampleAttachments: TaskAttachment[] = [
  {
    attachment_id: "att-img-1",
    name: "safari-bug.png",
    mime: "image/png",
    kind: "image",
    path: "C:/tmp/task-attachments/att-img-1_safari-bug.png",
    size_bytes: 24576,
    created_at_ms: 1700000001000,
  },
  {
    attachment_id: "att-file-1",
    name: "console.log",
    mime: "text/plain",
    kind: "file",
    path: "C:/tmp/task-attachments/att-file-1_console.log",
    size_bytes: 4096,
    created_at_ms: 1700000001100,
  },
];

let tasksState: Task[] = [
  {
    task_id: "task-epic",
    channel_id: "ch-web",
    number: 1,
    title: "Login page redesign",
    description: "Revamp login layout with responsive flex rules:\n\n![safari-bug.png](pig-att://att-img-1)\n\nSee attached log for details.",
    assignee_bot_id: "pig-architect",
    status: "in_review",
    depends_on: [],
    parent_task_id: null,
    execution_mode: "worktree",
    worktree_id: "wt-epic",
    workspace_cwd: "D:/Code/RustProjects/pig-code",
    attachments: sampleAttachments,
    creator_name: "我",
    comment_count: 1,
    result_summary: "Layout spec finalized.",
    created_at_ms: 1700000001000,
    updated_at_ms: 1700000003000,
  },
  {
    task_id: "task-sub",
    channel_id: "ch-web",
    number: 2,
    title: "Fix Safari flex height",
    description: "Ensure modal centers properly on WebKit.",
    assignee_bot_id: "pig-coder",
    status: "todo",
    depends_on: ["task-epic"],
    parent_task_id: "task-epic",
    attachments: [],
    creator_name: "我",
    comment_count: 0,
    result_summary: null,
    created_at_ms: 1700000002000,
    updated_at_ms: 1700000002000,
  },
  {
    task_id: "task-ops-1",
    channel_id: "ch-ops",
    number: 1,
    title: "Enable canary alerts",
    description: "Alert when p99 exceeds 500ms.",
    assignee_bot_id: "pig-coder",
    status: "in_progress",
    depends_on: [],
    parent_task_id: null,
    attachments: [],
    creator_name: "我",
    comment_count: 0,
    result_summary: null,
    created_at_ms: 1700000002500,
    updated_at_ms: 1700000002500,
  },
  {
    task_id: "task-proj-1",
    channel_id: "",
    number: 1,
    title: "Refactor auth middleware",
    description: "Standalone project task with active session.",
    assignee_bot_id: null,
    status: "in_progress",
    depends_on: [],
    parent_task_id: null,
    workspace_cwd: "D:/Code/RustProjects/pig-code",
    active_session_id: "sess-proj-1",
    attachments: [],
    creator_name: "我",
    comment_count: 0,
    result_summary: null,
    created_at_ms: 1700000002600,
    updated_at_ms: 1700000002600,
  },
];

const commentsState: Record<string, TaskComment[]> = {
  "task-epic": [
    {
      comment_id: "cmt-1",
      task_id: "task-epic",
      channel_id: "ch-web",
      author_kind: "bot",
      author_id: "pig-architect",
      author_name: "Architect",
      content: "Spec ready for review, attached Safari screenshot looks clear.",
      attachments: [],
      created_at_ms: 1700000002900,
    },
  ],
};

let dispatchedMessages: Array<{ channelId: string; content: string }> = [];

const syncTasksToStore = () => {
  const grouped: Record<string, Task[]> = { "": [], "ch-web": [], "ch-ops": [] };
  for (const t of tasksState) {
    if (!grouped[t.channel_id]) grouped[t.channel_id] = [];
    grouped[t.channel_id]!.push(t);
  }
  store.tasks.set(grouped);
};

store.loadAllTasks = async () => {
  syncTasksToStore();
  return [...tasksState];
};
store.upsertTask = async (task: Task, statusNote?: string) => {
  const idx = tasksState.findIndex((t) => t.task_id === task.task_id);
  const prev = idx >= 0 ? tasksState[idx]! : null;
  let nextTask = { ...task };
  if (idx >= 0) {
    tasksState[idx] = nextTask;
  } else {
    const chTasks = tasksState.filter((t) => t.channel_id === task.channel_id);
    const maxNum = chTasks.reduce((m, t) => Math.max(m, t.number ?? 0), 0);
    nextTask = { ...nextTask, number: maxNum + 1 };
    tasksState.push(nextTask);
  }
  const cleanNote = statusNote?.trim() || "";
  if (prev && prev.status !== nextTask.status) {
    const content = cleanNote
      ? `Status changed: ${prev.status} -> ${nextTask.status} — ${cleanNote}`
      : `Status changed: ${prev.status} -> ${nextTask.status}`;
    await store.addTaskComment(nextTask.task_id, content, [], false, "system");
  } else if (prev && cleanNote) {
    await store.addTaskComment(nextTask.task_id, `Status note (${nextTask.status}): ${cleanNote}`, [], false, "system");
  }
  syncTasksToStore();
  return nextTask;
};
store.deleteTask = async (_cid: string, taskId: string) => {
  tasksState = tasksState.filter((t) => t.task_id !== taskId);
  syncTasksToStore();
  return true;
};
store.loadTaskComments = async (taskId: string) => {
  const list = [...(commentsState[taskId] ?? [])];
  store.taskComments.update((all) => ({ ...all, [taskId]: list }));
  return list;
};
store.addTaskComment = async (
  taskId: string,
  content: string,
  attachments: TaskAttachment[] = [],
  _notify = false,
  authorKind?: "human" | "bot" | "system",
) => {
  const target = tasksState.find((t) => t.task_id === taskId)!;
  const saved: TaskComment = {
    comment_id: `cmt-${Date.now()}-${Math.random().toString(36).slice(2, 5)}`,
    task_id: taskId,
    channel_id: target.channel_id,
    author_kind: authorKind ?? "human",
    author_id: authorKind === "system" ? "system" : "user",
    author_name: authorKind === "system" ? "System" : "User",
    content,
    attachments,
    created_at_ms: Date.now(),
  };
  commentsState[taskId] = [...(commentsState[taskId] ?? []), saved];
  target.comment_count = commentsState[taskId]!.length;
  store.taskComments.update((all) => ({ ...all, [taskId]: [...commentsState[taskId]!] }));
  syncTasksToStore();
  return saved;
};
store.sendTeamMessage = async (cid: string, content: string) => {
  dispatchedMessages.push({ channelId: cid, content });
  const msg: TeamMessage = {
    message_id: `msg-${Date.now()}`,
    channel_id: cid,
    thread_id: null,
    sender_kind: "human",
    sender_id: "user",
    sender_name: "User",
    content,
    mentions: [],
    hop: 0,
    created_at_ms: Date.now(),
  };
  return { human_message: msg, bot_messages: [], assignments: [], queued: true };
};
store.agent.dispatchTask = async (params) => {
  const idx = tasksState.findIndex((t) => t.task_id === params.task_id);
  if (idx < 0) {
    return { dispatched: false, error: `task ${params.task_id} not found` };
  }
  const current = tasksState[idx]!;
  const existingSid = current.active_session_id ?? null;
  const isRunning = Boolean(existingSid && store.running()[existingSid]);
  if (isRunning && !params.force_handoff && !params.steer_if_running) {
    const activeLabel = store.sessions().find((s) => s.id === existingSid)?.title || existingSid || current.title;
    return {
      dispatched: false,
      conflict: true,
      active_session_id: existingSid,
      active_label: activeLabel,
    };
  }
  const sessionId = (params.resume_existing_session && existingSid) ? existingSid : `sess-${current.task_id}`;
  const nextStatus = params.keep_status || current.status === "done" || current.status === "cancelled"
    ? current.status
    : "in_progress";
  const updated: Task = {
    ...current,
    status: nextStatus,
    active_session_id: sessionId,
    updated_at_ms: Date.now(),
  };
  tasksState[idx] = updated;
  syncTasksToStore();
  return {
    dispatched: true,
    task: updated,
    session_id: sessionId,
    reused_session: Boolean(params.resume_existing_session && existingSid),
    steered: Boolean(params.steer_if_running && isRunning),
    worktree_status: worktreeState[current.task_id] ?? null,
  };
};
store.refreshWorktrees = async () => [];
store.taskAttachmentDataUrl = () =>
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";

const worktreeState: Record<string, import("../app/protocol").WorktreeStatus | null> = {
  "task-epic": {
    worktree: {
      id: "wt-epic",
      repo_root: "D:/Code/RustProjects/pig-code",
      repo_name: "pig-code",
      worktree_path: "D:/Data/worktrees/pig-code/task-1",
      branch: "pig/task-1",
      base_branch: "main",
      base_sha: "abc1234",
      created_at_ms: 1700000001000,
      session_id: "sess-epic",
      bot_id: "pig-architect",
    },
    exists: true,
    commits_ahead: 2,
    dirty_files: 1,
    diff_files: [
      { path: "apps/web/login.tsx", additions: 42, deletions: 11, status: "M" },
      { path: "apps/web/login.css", additions: 14, deletions: 2, status: "A" },
    ],
  },
};

const worktreeFileDiffs: Record<string, import("../app/protocol").WorktreeFileDiff> = {
  "apps/web/login.tsx": {
    path: "apps/web/login.tsx",
    old_content: [
      "export function LoginForm() {",
      "  return (",
      "    <div className=\"login-box\">",
      "      <h1>Sign in</h1>",
      "      <button>Login</button>",
      "    </div>",
      "  );",
      "}",
      "",
    ].join("\n"),
    new_content: [
      "export function LoginForm() {",
      "  return (",
      "    <div className=\"login-box flex-col gap-4\">",
      "      <h1>Welcome back</h1>",
      "      <button className=\"primary-btn\">Sign in</button>",
      "    </div>",
      "  );",
      "}",
      "",
    ].join("\n"),
    diff: "",
    note: null,
  },
  "apps/web/login.css": {
    path: "apps/web/login.css",
    old_content: "",
    new_content: ".login-box {\n  display: flex;\n  padding: 24px;\n}\n",
    diff: "",
    note: null,
  },
};

store.loadTaskWorktreeStatus = async (taskId: string) => {
  const status = worktreeState[taskId] ?? null;
  store.taskWorktrees.update((all) => ({ ...all, [taskId]: status }));
  return status;
};

store.loadTaskWorktreeDiff = async (taskId: string, path: string) => {
  const diff = worktreeFileDiffs[path] ?? {
    path,
    old_content: "",
    new_content: "",
    diff: "",
    note: null,
  };
  store.taskWorktreeDiffs.update((all) => ({ ...all, [`${taskId}:${path}`]: diff }));
  return diff;
};

store.mergeTaskWorktree = async (task) => {
  worktreeState[task.task_id] = null;
  store.taskWorktrees.update((all) => ({ ...all, [task.task_id]: null }));
  await store.upsertTask({
    ...task,
    worktree_id: null,
    updated_at_ms: Date.now(),
  });
  store.taskWorktreeNotice.set("已将 `pig/task-1` 合并至 `main` 并清理 Worktree。");
  return {
    id: "wt-epic",
    merged_branch: "pig/task-1",
    target_branch: "main",
    removed_worktree: true,
    summary: "Merged pig/task-1 into main",
  };
};

store.acceptTaskReview = async (task, action) => {
  const updated: Task = {
    ...task,
    status: "done",
    worktree_id: action === "merge_and_cleanup" ? null : task.worktree_id,
    updated_at_ms: Date.now(),
  };
  await store.upsertTask(updated);
  if (action === "merge_and_cleanup") {
    worktreeState[task.task_id] = null;
    store.taskWorktrees.update((all) => ({ ...all, [task.task_id]: null }));
    store.taskWorktreeNotice.set("已将 `pig/task-1` 合并至 `main` 并清理 Worktree。");
  }
  return {
    task: updated,
    merge_result: action === "merge_and_cleanup"
      ? {
          id: "wt-epic",
          merged_branch: "pig/task-1",
          target_branch: "main",
          removed_worktree: true,
          summary: "Merged pig/task-1 into main",
        }
      : null,
    worktree_removed: action === "merge_and_cleanup",
    branch_retained: action !== "merge_and_cleanup",
    kept_dirty_worktree: false,
  };
};

store.bots.set(bots);
store.teamChannels.set(channels);
store.running.set({ "sess-proj-1": true });
store.workMode.set("bot");
store.tasksWorkspaceOpen.set(true);
store.tasksWorkspaceChannelFilter.set("all");
syncTasksToStore();

function Fixture() {
  return (
    <View class="h-full w-full bg-background">
      <TasksWorkspace store={store} themeStore={themeStore} />
    </View>
  );
}

mount(Fixture);
