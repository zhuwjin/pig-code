import { mount, Text, View } from "nsh";
import { Button } from "nsh/base";
import { Sidebar } from "../app/components/sidebar";
import { NeedsYouWorkspace } from "../app/components/needs-you-workspace";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import type { BotProfile, Routine, RoutineRun, SessionMeta } from "../app/protocol";

const store = new AgentStore(true);
const themeStore = new ThemeStore();

const nowSec = Math.floor(Date.now() / 1000);
const workspacePath = "/repo/alpha";

const bots: BotProfile[] = [
  {
    bot_id: "bot-a",
    name: "Digest Bot",
    description: "Daily repo digest",
    avatar: "sparkles",
    system_prompt: "Summarize daily changes.",
    capabilities: {
      session_dispatch: true,
      control_plane: false,
      mcp: false,
      skills: false,
      network: false,
      browser: false,
      subagents: false,
    },
    builtin: false,
    created_at_ms: Date.now() - 10_000,
    updated_at_ms: Date.now(),
  },
];

const sessions: SessionMeta[] = [
  {
    id: "s1",
    cwd: workspacePath,
    title: "Active Session",
    created_at: nowSec - 300,
    updated_at: nowSec - 60,
    pinned: false,
    archived: false,
  },
  {
    id: "s2",
    cwd: workspacePath,
    title: "Background Session",
    created_at: nowSec - 200,
    updated_at: nowSec - 30,
    pinned: false,
    archived: false,
  },
  {
    id: "s3",
    cwd: workspacePath,
    title: "Approval Session",
    created_at: nowSec - 150,
    updated_at: nowSec - 20,
    pinned: false,
    archived: false,
  },
  {
    id: "bot-s1",
    cwd: "",
    title: "Digest Main",
    created_at: nowSec - 100,
    updated_at: nowSec - 10,
    pinned: false,
    archived: false,
    bot_id: "bot-a",
    global: true,
  },
];

store.cwd.set(workspacePath);
store.localCwd.set(workspacePath);
store.workspaces.set([{ path: workspacePath, added_at: nowSec - 500, hidden: false, alias: "Alpha" }]);
store.bots.set(bots);
store.sessions.set(sessions);
store.current.set("s1");
store.workMode.set("project");

// Stub openSession and approval network calls so fixture clicks update state locally without a daemon.
store.openSession = (sessionId: string) => {
  store.needsYouOpen.set(false);
  store.markSessionRead(sessionId);
  store.current.set(sessionId);
};
store.openBotContact = (botId: string) => {
  store.needsYouOpen.set(false);
  store.markBotRoutinesRead(botId);
  store.workMode.set("bot");
  store.heroBotId.set(botId);
};
store.answerApprovalForSession = (sessionId: string) => {
  store.approvals.update((all) => {
    const next = { ...all };
    delete next[sessionId];
    return next;
  });
};
store.loadAllTasks = async () => [];
store.loadAllRoutines = async () => [];

const botRoutine: Routine = {
  routine_id: "rt-digest",
  name: "Morning Digest",
  prompt: "Check overnight status",
  bot_id: "bot-a",
  cwd: null,
  target_session_id: null,
  schedule: { kind: "interval", every_secs: 3600 },
  channel: "alongside",
  quiet_when_no_update: true,
  approval_timeout_secs: 1800,
  expires_at_ms: null,
  enabled: true,
  next_run_at_ms: null,
  last_run_at_ms: Date.now(),
  last_status: "succeeded",
  created_at_ms: Date.now() - 10_000,
  updated_at_ms: Date.now(),
};

function App() {
  return (
    <View class="h-full w-full flex-row bg-background">
      <View class="h-full w-64 border-r border-border">
        <Sidebar
          store={store}
          themeStore={themeStore}
          mode="workspace"
          settingsPage="models"
          onNavigateSettings={() => {}}
          onBackSettings={() => {}}
          onToggle={() => {}}
          onOpenSettings={() => {}}
          onOpenSearch={() => {}}
        />
      </View>
      <View class="flex-1 gap-2 p-4">
        <Text testID="badge-total">{`badge:${store.totalBadgeCount()}`}</Text>
        <Button
          testID="trigger-bot-routine"
          onPress={() => {
            const run: RoutineRun = {
              run_id: `run-${Date.now()}`,
              routine_id: botRoutine.routine_id,
              trigger: "schedule",
              delivery_id: null,
              session_id: "ephemeral-1",
              status: "succeeded",
              quiet: false,
              summary: "2 PRs merged overnight.",
              error: null,
              started_at_ms: Date.now() - 500,
              ended_at_ms: Date.now(),
            };
            store.handleRoutineRunFinished(botRoutine, run);
          }}
        >
          <Text>Trigger Bot Routine</Text>
        </Button>
        <Button
          testID="trigger-bot-question"
          onPress={() => {
            store.questions.update((all) => ({
              ...all,
              "bot-s1": {
                requestId: "q-1",
                questions: [{ header: "Deploy", question: "Proceed to production?", options: [], multi_select: false }],
              },
            }));
          }}
        >
          <Text>Trigger Bot Question</Text>
        </Button>
        <Button
          testID="trigger-project-unread"
          onPress={() => {
            store.unreadSessions.update((all) => ({ ...all, s2: (all.s2 ?? 0) + 1 }));
          }}
        >
          <Text>Trigger Project Unread</Text>
        </Button>
        <Button
          testID="trigger-project-approval"
          onPress={() => {
            store.approvals.update((all) => ({
              ...all,
              s3: [
                {
                  requestId: "a-1",
                  tool: "Bash",
                  detail: "rm -rf build",
                  dangerKey: null,
                  requestedWriteRoots: [],
                  availableDecisions: ["Allow", "Reject"],
                },
              ],
            }));
          }}
        >
          <Text>Trigger Project Approval</Text>
        </Button>
        <Button
          testID="trigger-review-task"
          onPress={() => {
            store.tasks.update((all) => ({
              ...all,
              "": [
                {
                  task_id: "t-review",
                  channel_id: "",
                  number: 42,
                  title: "Review sandbox fix",
                  description: "Verify diff before merge",
                  status: "in_review",
                  workspace_cwd: workspacePath,
                  execution_mode: "worktree",
                  created_at_ms: Date.now() - 1000,
                  updated_at_ms: Date.now(),
                },
              ],
            }));
          }}
        >
          <Text>Trigger Review Task</Text>
        </Button>
        <If when={store.needsYouOpen()}>
          <View class="min-h-0 flex-1 border-t border-border pt-2">
            <NeedsYouWorkspace store={store} themeStore={themeStore} />
          </View>
        </If>
      </View>
    </View>
  );
}

mount(App);
