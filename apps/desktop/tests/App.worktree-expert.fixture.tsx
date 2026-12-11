import { mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { BotInspectorContent } from "../app/components/bot-inspector";
import { MessageList } from "../app/components/messages";
import type { ChatItem, SessionNotification } from "../app/protocol";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";

const store = new AgentStore(true);
const themeStore = new ThemeStore();
const sessionId = "s-proj-1";
const invokedExperts = signal<string[]>([]);

store.bots.set([
  {
    bot_id: "pig-architect",
    name: "Architect",
    avatar: "brain",
    description: "Systems architect",
    system_prompt: "Review architecture invariants.",
    provider_id: null,
    model_id: "claude-opus-4-6",
    reasoning_level: null,
    allowed_folders: [],
    capabilities: {
      control_plane: false,
      mcp: true,
      skills: true,
      network: true,
      browser: false,
      subagents: true,
    },
    builtin: true,
    created_at_ms: 1,
    updated_at_ms: 1,
  },
]);

store.sessions.set([
  {
    id: sessionId,
    title: "Auth refactor",
    cwd: "/tmp/pig-code",
    created_at: 1,
    updated_at: 2,
    pinned: false,
    archived: false,
    bot_id: null,
    global: false,
    permissions: {
      sandbox: { mode: "workspace_write" },
      approval: "on_request",
      reviewer: "user",
    },
  },
  {
    id: "s-wt-1",
    title: "OAuth refresh worktree",
    cwd: "/tmp/pig-code-wt",
    worktree_repo_root: "/tmp/pig-code",
    worktree_branch: "pig/oauth-refresh",
    created_at: 1,
    updated_at: 3,
    pinned: false,
    archived: false,
    bot_id: null,
    global: false,
    permissions: {
      sandbox: { mode: "workspace_write" },
      approval: "on_request",
      reviewer: "user",
    },
  },
  {
    id: "s-proj-2",
    title: "Billing idempotency",
    cwd: "/tmp/billing-api",
    created_at: 1,
    updated_at: 4,
    pinned: false,
    archived: false,
    bot_id: null,
    global: false,
    permissions: {
      sandbox: { mode: "workspace_write" },
      approval: "on_request",
      reviewer: "user",
    },
  },
]);

store.botParticipations.set({
  "pig-architect": [
    {
      id: "pig-architect:s-proj-2:expert_mention",
      bot_id: "pig-architect",
      session_id: "s-proj-2",
      session_title: "Billing idempotency",
      cwd: "/tmp/billing-api",
      worktree_branch: "pig/fix-idempotency",
      kind: "expert_mention",
      summary: "Verified idempotency key locking order.",
      updated_at_ms: 1000,
    },
  ],
});

// Intercept invokeProjectExpert, loadBotParticipations & openSession for deterministic unit verification
(store as unknown as {
  invokeProjectExpert: (sid: string, bid: string, prompt: string, files: string[]) => Promise<void>;
  loadBotParticipations: (bid: string) => Promise<unknown>;
  openSession: (sid: string) => void;
}).invokeProjectExpert = async (sid, bid, prompt) => {
  invokedExperts.update((all) => [...all, `${sid}:${bid}:${prompt}`]);
};
(store as unknown as {
  loadBotParticipations: (bid: string) => Promise<unknown>;
}).loadBotParticipations = async (bid) => store.botParticipations()[bid] ?? [];
(store as unknown as {
  openSession: (sid: string) => void;
}).openSession = (sid) => {
  store.current.set(sid);
};

const dispatchedNotification: SessionNotification = {
  id: "dispatched-1",
  source: {
    kind: "dispatched_session",
    target_session_id: "s-wt-1",
    cwd: "/tmp/pig-code-wt",
    worktree_branch: "pig/oauth-refresh",
    worktree_repo_root: "/tmp/pig-code",
    additions: 42,
    deletions: 7,
    changed_files: 3,
  },
  status: "completed",
  severity: "info",
  description: "Implement OAuth token refresh",
  title: "Dispatched session completed",
  body: "Worktree branch: pig/oauth-refresh\nChanges: 3 file(s) (+42 -7)",
  duration_ms: 12_000,
  output: {
    type: "preview",
    text: "Added refresh lock and unit tests.",
    total_bytes: 34,
    truncated: false,
  },
};

const items: ChatItem[] = [
  { kind: "notification", id: "note-wt-1", notifications: [dispatchedNotification], sentAtMs: 10 },
  {
    kind: "expert",
    id: "exp-1",
    botId: "pig-architect",
    botName: "Architect",
    model: "claude-opus-4-6",
    text: "Lock acquisition must stay outside the retry loop.",
    sentAtMs: 20,
  },
];

store.current.set(sessionId);
store.items.set({ [sessionId]: items });
store.expertStreams.set({
  [sessionId]: {
    session_id: sessionId,
    bot_id: "pig-architect",
    bot_name: "Architect",
    model: "claude-opus-4-6",
    running: true,
    text: "Checking edge cases…",
  },
});

mount(() => (
  <View class="h-[680px] w-[1120px] flex-row gap-3 bg-background p-3">
    <View class="min-w-0 flex-1 gap-2">
      <View class="flex-row items-center gap-3">
        <Text testID="active-session">{store.current() ?? "none"}</Text>
        <Text testID="panel-kind">{store.rightPanelRequest()?.kind ?? "none"}</Text>
        <Text testID="expert-invocations">{invokedExperts().join("|") || "none"}</Text>
        <Text testID="draft-expert-bot">{store.draftExpertBotId() ?? "none"}</Text>
        <Button
          testID="trigger-expert-send"
          onPress={() => {
            store.draftExpertBotId.set("pig-architect");
            store.draft.set("@pig-architect check token expiry");
            store.send();
          }}
        >
          <Text>Send Expert</Text>
        </Button>
      </View>
      <MessageList store={store} themeStore={themeStore} items={items} />
    </View>
    <View class="w-80 border-l border-border">
      <BotInspectorContent store={store} themeStore={themeStore} botId="pig-architect" />
    </View>
  </View>
));
