import { mount, Text, View } from "nsh";
import { Button } from "nsh/base";
import { Sidebar } from "../app/components/sidebar";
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
      workspace_tools: false,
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

// Stub openSession network call so fixture clicks update state locally without a daemon.
store.openSession = (sessionId: string) => {
  store.markSessionRead(sessionId);
  store.current.set(sessionId);
};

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
      </View>
    </View>
  );
}

mount(App);
