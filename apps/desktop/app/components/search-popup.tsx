import { computed, effect, keymap, linkedSignal, List, signal, Text, token, View, type InputRef, type ListRef } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE } from "../ui/glass";
import { t, tCount } from "../i18n";
import type {
  BotProfile,
  SessionContentHit,
  SessionMeta,
  Task,
  TeamChannel,
  TeamMessageSearchHit,
  TeamThread,
  WorkspaceMeta,
} from "../protocol";
import type { UiContext } from "../ui-context";
import { workspaceName } from "../ui-context";
import { BotAvatar, GroupAvatarStack } from "./bot-avatar";
import { Icon } from "./icon";
import { ShortcutBadge } from "./shortcuts-ui";
import { formatSessionTime } from "./sidebar";
import { taskRefLabel, taskStatusLabelKey } from "./task-dialog";

export const SEARCH_TABS = ["all", "workspaces", "sessions"] as const;
export type SearchTab = typeof SEARCH_TABS[number];

export const BOT_SEARCH_TABS = ["all", "bots", "channels", "messages"] as const;
export type BotSearchTab = typeof BOT_SEARCH_TABS[number];

export const UNIFIED_SEARCH_TABS = ["all", "actions", "workspaces", "sessions", "tasks", "bots", "messages"] as const;
export type UnifiedSearchTab = typeof UNIFIED_SEARCH_TABS[number];

export interface AppPaletteAction {
  id: string;
  title: string;
  detail?: string;
  keywords?: string;
  shortcut?: string;
  icon?: string;
  run: () => void;
}

export type SearchSnippet = {
  before: string;
  hit: string;
  after: string;
};

type ProjectSearchResultKind = "action" | "workspace" | "session" | "task" | "content" | "command";
type BotSearchResultKind = "bot" | "channel" | "thread" | "bot_session" | "bot_content" | "team_content";
type SearchResultKind = ProjectSearchResultKind | BotSearchResultKind;

export type SearchResult = {
  id: string;
  kind: SearchResultKind;
  title: string;
  detail: string;
  path: string;
  snippet?: SearchSnippet;
  actionId?: string;
  shortcut?: string;
  iconName?: string;
  pluginInstance?: string;
  commandId?: string;
  botId?: string;
  channelId?: string;
  threadId?: string | null;
  messageId?: string;
  sessionId?: string;
  taskId?: string;
};

type SearchListItem =
  | { id: string; kind: "header"; label: string; group: SearchResultKind }
  | { id: string; kind: "row"; result: SearchResult; index: number };

export function nextSearchTab(tab: SearchTab, delta: number): SearchTab {
  const index = SEARCH_TABS.indexOf(tab);
  return SEARCH_TABS[(index + delta + SEARCH_TABS.length) % SEARCH_TABS.length];
}

export function nextBotSearchTab(tab: BotSearchTab, delta: number): BotSearchTab {
  const index = BOT_SEARCH_TABS.indexOf(tab);
  return BOT_SEARCH_TABS[(index + delta + BOT_SEARCH_TABS.length) % BOT_SEARCH_TABS.length];
}

export function nextUnifiedSearchTab(tab: UnifiedSearchTab, delta: number): UnifiedSearchTab {
  const index = UNIFIED_SEARCH_TABS.indexOf(tab);
  return UNIFIED_SEARCH_TABS[(index + delta + UNIFIED_SEARCH_TABS.length) % UNIFIED_SEARCH_TABS.length];
}

export function nextSearchSelection(index: number, delta: number, count: number): number {
  return count === 0 ? 0 : (index + delta + count) % count;
}

export function buildSearchResults(options: {
  query: string;
  tab: SearchTab;
  cwd: string;
  sessions: SessionMeta[];
  workspaces: WorkspaceMeta[];
  contentHits?: SessionContentHit[];
  commands?: { instance: string; title: string; commandId: string }[];
}): SearchResult[] {
  const query = options.query.trim().toLowerCase();
  const matches = (value: string) => !query || value.toLowerCase().includes(query);
  // Project search is strictly scoped to project/global sessions, excluding Bot DMs and Team Channel sessions.
  const sessions = options.sessions
    .filter((session) => !session.archived && !session.bot_id && !session.channel_id)
    .sort((a, b) => b.updated_at - a.updated_at);
  const hidden = new Set(options.workspaces.filter((workspace) => workspace.hidden).map((workspace) => workspace.path));
  const activity = new Map<string, number>();
  for (const session of sessions) {
    if (!hidden.has(session.cwd)) {
      activity.set(session.cwd, Math.max(activity.get(session.cwd) ?? 0, session.updated_at));
    }
  }
  for (const workspace of options.workspaces) {
    if (!workspace.hidden && !activity.has(workspace.path)) activity.set(workspace.path, 0);
  }
  if (!hidden.has(options.cwd) && !activity.has(options.cwd)) activity.set(options.cwd, 0);
  const displayWorkspaceName = (path: string) =>
    options.workspaces.find((workspace) => workspace.path === path)?.alias || workspaceName(path);
  const workspaces = options.tab === "sessions" ? [] : [...activity.entries()]
    .sort(([, a], [, b]) => b - a)
    .map(([path]) => path)
    .filter((path) => matches(displayWorkspaceName(path)) || matches(path))
    .map((path): SearchResult => ({
      id: `workspace:${path}`,
      kind: "workspace",
      title: displayWorkspaceName(path),
      detail: path,
      path,
    }));
  if (options.tab === "workspaces") return workspaces;

  const titleSessions = sessions
    .filter((session) => matches(session.title))
    .slice(0, 50);
  const titleIds = new Set(titleSessions.map((session) => session.id));
  const sessionRow = (session: SessionMeta, content?: SessionContentHit): SearchResult => ({
    id: session.id,
    kind: content ? "content" : "session",
    title: session.title || t("search.untitled_session"),
    detail: `${displayWorkspaceName(session.cwd)} · ${formatSessionTime(session.updated_at)}`,
    path: session.cwd,
    sessionId: session.id,
    snippet: content,
  });
  const titleResults = titleSessions.map((session) => sessionRow(session));
  const contentResults = (options.contentHits ?? [])
    .filter((hit) => !titleIds.has(hit.session_id))
    .map((hit) => ({ hit, session: sessions.find((session) => session.id === hit.session_id) }))
    .filter((entry): entry is { hit: SessionContentHit; session: SessionMeta } => Boolean(entry.session))
    .sort((a, b) => b.session.updated_at - a.session.updated_at)
    .slice(0, 20)
    .map(({ hit, session }) => sessionRow(session, hit));
  const commands = options.tab === "all" ? (options.commands ?? [])
    .filter((command) => matches(command.title))
    .map((command): SearchResult => ({
      id: `command:${command.instance}:${command.commandId}`,
      kind: "command",
      title: command.title,
      detail: t("search.plugin_command"),
      path: "",
      pluginInstance: command.instance,
      commandId: command.commandId,
    })) : [];
  return [...workspaces, ...titleResults, ...contentResults, ...commands];
}

export function buildBotSearchResults(options: {
  query: string;
  tab: BotSearchTab;
  bots: BotProfile[];
  sessions: SessionMeta[];
  channels: TeamChannel[];
  threadsByChannel: Record<string, TeamThread[]>;
  contentHits?: SessionContentHit[];
  teamHits?: TeamMessageSearchHit[];
}): SearchResult[] {
  const query = options.query.trim().toLowerCase();
  const matches = (value: string) => !query || value.toLowerCase().includes(query);
  const botById = new Map(options.bots.map((bot) => [bot.bot_id, bot]));
  const channelById = new Map(options.channels.map((channel) => [channel.channel_id, channel]));

  // 1. Bots
  const botResults: SearchResult[] = (options.tab === "all" || options.tab === "bots")
    ? options.bots
      .filter((bot) => matches(bot.name) || matches(bot.bot_id) || matches(bot.description))
      .map((bot): SearchResult => ({
        id: `bot:${bot.bot_id}`,
        kind: "bot",
        title: bot.name,
        detail: bot.description.trim() || `@${bot.bot_id}`,
        path: "",
        botId: bot.bot_id,
      }))
    : [];
  if (options.tab === "bots") return botResults;

  // 2. Team Channels & Topic Threads
  const includeChannels = options.tab === "all" || options.tab === "channels";
  const channelResults: SearchResult[] = includeChannels
    ? [...options.channels]
      .sort((a, b) => b.updated_at_ms - a.updated_at_ms)
      .filter((channel) => {
        if (matches(channel.name) || matches(channel.channel_id) || matches(channel.description)) {
          return true;
        }
        return channel.member_bot_ids.some((id) => {
          const member = botById.get(id);
          return matches(id) || (member ? matches(member.name) : false);
        });
      })
      .map((channel): SearchResult => ({
        id: `channel:${channel.channel_id}`,
        kind: "channel",
        title: channel.name,
        detail: channel.description.trim()
          || t("team.header.members_count", { count: String(channel.member_bot_ids.length) }),
        path: "",
        channelId: channel.channel_id,
        threadId: null,
      }))
    : [];

  const threadResults: SearchResult[] = includeChannels
    ? Object.entries(options.threadsByChannel)
      .flatMap(([channelId, threads]) => {
        const channel = channelById.get(channelId);
        if (!channel) return [];
        return threads.map((thread) => ({ channel, thread }));
      })
      .sort((a, b) => b.thread.updated_at_ms - a.thread.updated_at_ms)
      .filter(({ channel, thread }) => {
        const title = thread.title.trim();
        if (!query) return options.tab === "channels";
        return matches(title || t("team.thread.untitled")) || matches(`${channel.name} ${title}`);
      })
      .slice(0, 30)
      .map(({ channel, thread }): SearchResult => ({
        id: `thread:${thread.thread_id}`,
        kind: "thread",
        title: thread.title.trim() || t("team.thread.untitled"),
        detail: `${channel.name} · ${formatSessionTime(thread.updated_at_ms)}`,
        path: "",
        channelId: channel.channel_id,
        threadId: thread.thread_id,
      }))
    : [];
  if (options.tab === "channels") return [...channelResults, ...threadResults];

  // 3. Bot DM Sessions + Content Hits + Team Channel Message Hits
  const botSessions = options.sessions
    .filter((session) => !session.archived && Boolean(session.bot_id) && !session.channel_id)
    .sort((a, b) => b.updated_at - a.updated_at);
  const botSessionLimit = query ? 30 : (options.tab === "all" ? 12 : 40);
  const titleSessions = botSessions
    .filter((session) => {
      if (!query) return true;
      const bot = session.bot_id ? botById.get(session.bot_id) : undefined;
      return matches(session.title) || (bot ? matches(bot.name) : false);
    })
    .slice(0, botSessionLimit);
  const titleIds = new Set(titleSessions.map((session) => session.id));
  const botSessionRow = (session: SessionMeta, content?: SessionContentHit): SearchResult => {
    const bot = session.bot_id ? botById.get(session.bot_id) : undefined;
    const botLabel = bot?.name ?? session.bot_id ?? "";
    return {
      id: content ? `bot-content:${session.id}` : `bot-session:${session.id}`,
      kind: content ? "bot_content" : "bot_session",
      title: session.title.trim() || t("bot.side_thread.main"),
      detail: botLabel ? `${botLabel} · ${formatSessionTime(session.updated_at)}` : formatSessionTime(session.updated_at),
      path: "",
      botId: session.bot_id ?? undefined,
      sessionId: session.id,
      snippet: content,
    };
  };
  const botSessionResults = titleSessions.map((session) => botSessionRow(session));
  const botContentResults = (options.contentHits ?? [])
    .filter((hit) => !titleIds.has(hit.session_id))
    .map((hit) => ({ hit, session: botSessions.find((session) => session.id === hit.session_id) }))
    .filter((entry): entry is { hit: SessionContentHit; session: SessionMeta } => Boolean(entry.session))
    .sort((a, b) => b.session.updated_at - a.session.updated_at)
    .slice(0, 20)
    .map(({ hit, session }) => botSessionRow(session, hit));

  const teamContentResults: SearchResult[] = (options.teamHits ?? [])
    .filter((hit) => channelById.has(hit.channel_id))
    .slice(0, 25)
    .map((hit): SearchResult => {
      const channel = channelById.get(hit.channel_id)!;
      const thread = hit.thread_id
        ? (options.threadsByChannel[hit.channel_id] ?? []).find((entry) => entry.thread_id === hit.thread_id)
        : undefined;
      const location = thread
        ? `${channel.name} · ${thread.title.trim() || t("team.thread.untitled")}`
        : channel.name;
      return {
        id: `team-content:${hit.message_id}`,
        kind: "team_content",
        title: location,
        detail: `${hit.sender_name} · ${formatSessionTime(hit.created_at_ms)}`,
        path: "",
        channelId: hit.channel_id,
        threadId: hit.thread_id ?? null,
        messageId: hit.message_id,
        snippet: { before: hit.before, hit: hit.hit, after: hit.after },
      };
    });

  return [
    ...botResults,
    ...channelResults,
    ...threadResults,
    ...botSessionResults,
    ...botContentResults,
    ...teamContentResults,
  ];
}

export function buildUnifiedSearchResults(options: {
  query: string;
  tab: UnifiedSearchTab;
  cwd: string;
  sessions: SessionMeta[];
  workspaces: WorkspaceMeta[];
  tasks: Task[];
  bots: BotProfile[];
  channels: TeamChannel[];
  threadsByChannel: Record<string, TeamThread[]>;
  contentHits?: SessionContentHit[];
  teamHits?: TeamMessageSearchHit[];
  commands?: { instance: string; title: string; commandId: string }[];
  actions?: readonly AppPaletteAction[];
}): SearchResult[] {
  const rawTrimmed = options.query.trim();
  const actionPrefix = rawTrimmed.startsWith(">");
  const effectiveQuery = actionPrefix ? rawTrimmed.slice(1).trim() : rawTrimmed;
  const query = effectiveQuery.toLowerCase();
  const matches = (value: string) => !query || value.toLowerCase().includes(query);

  const actionResults: SearchResult[] =
    actionPrefix || options.tab === "actions" || (options.tab === "all" && query.length > 0)
      ? (options.actions ?? [])
          .filter(
            (action) =>
              matches(action.title) ||
              matches(action.detail ?? "") ||
              matches(action.keywords ?? ""),
          )
          .slice(0, options.tab === "actions" || actionPrefix ? 40 : 8)
          .map((action): SearchResult => ({
            id: `action:${action.id}`,
            kind: "action",
            title: action.title,
            detail: action.detail ?? "",
            path: "",
            actionId: action.id,
            shortcut: action.shortcut,
            iconName: action.icon,
          }))
      : [];

  if (actionPrefix || options.tab === "actions") {
    const pluginCmds: SearchResult[] = (options.commands ?? [])
      .filter((cmd) => matches(cmd.title))
      .map((cmd): SearchResult => ({
        id: `command:${cmd.instance}:${cmd.commandId}`,
        kind: "command",
        title: cmd.title,
        detail: cmd.commandId,
        path: "",
        pluginInstance: cmd.instance,
        commandId: cmd.commandId,
      }));
    return [...actionResults, ...pluginCmds];
  }

  const projectResults = options.tab === "all" || options.tab === "workspaces" || options.tab === "sessions" || options.tab === "messages"
    ? buildSearchResults({
        query: options.query,
        tab: options.tab === "workspaces" ? "workspaces" : options.tab === "sessions" || options.tab === "messages" ? "sessions" : "all",
        cwd: options.cwd,
        sessions: options.sessions,
        workspaces: options.workspaces,
        contentHits: options.contentHits,
        commands: options.tab === "all" ? options.commands : [],
      })
    : [];

  const botTab: BotSearchTab = options.tab === "messages" ? "messages" : "all";
  const botResults = options.tab === "all" || options.tab === "bots" || options.tab === "sessions" || options.tab === "messages"
    ? buildBotSearchResults({
        query: options.query,
        tab: botTab,
        bots: options.bots,
        sessions: options.sessions,
        channels: options.channels,
        threadsByChannel: options.threadsByChannel,
        contentHits: options.contentHits,
        teamHits: options.teamHits,
      })
    : [];

  const taskResults: SearchResult[] = options.tab === "all" || options.tab === "tasks"
    ? [...options.tasks]
        .sort((a, b) => b.updated_at_ms - a.updated_at_ms)
        .filter((task) =>
          matches(task.title)
          || matches(task.description)
          || matches(taskRefLabel(task))
          || matches(task.workspace_cwd ?? ""),
        )
        .slice(0, 30)
        .map((task): SearchResult => ({
          id: `task:${task.task_id}`,
          kind: "task",
          title: `${taskRefLabel(task)} ${task.title}`,
          detail: [
            t(taskStatusLabelKey(task.status)),
            task.workspace_cwd ? workspaceName(task.workspace_cwd) : "",
          ].filter(Boolean).join(" · "),
          path: task.workspace_cwd ?? "",
          taskId: task.task_id,
        }))
    : [];

  if (options.tab === "workspaces") return projectResults.filter((r) => r.kind === "workspace");
  if (options.tab === "tasks") return taskResults;
  if (options.tab === "bots") {
    return botResults.filter((r) => r.kind === "bot" || r.kind === "channel" || r.kind === "thread");
  }
  if (options.tab === "sessions") {
    return [
      ...projectResults.filter((r) => r.kind === "session" || r.kind === "content"),
      ...botResults.filter((r) => r.kind === "bot_session" || r.kind === "bot_content"),
    ];
  }
  if (options.tab === "messages") {
    return [
      ...projectResults.filter((r) => r.kind === "content"),
      ...botResults.filter((r) => r.kind === "bot_content" || r.kind === "team_content"),
    ];
  }
  return [...actionResults, ...projectResults, ...taskResults, ...botResults];
}

function groupLabelKey(kind: SearchResultKind) {
  switch (kind) {
    case "action": return "search.groups.actions" as const;
    case "workspace": return "search.groups.workspaces" as const;
    case "session": return "search.groups.sessions" as const;
    case "task": return "search.groups.tasks" as const;
    case "content": return "search.groups.content" as const;
    case "command": return "search.groups.commands" as const;
    case "bot": return "search.groups.bots" as const;
    case "channel": return "search.groups.channels" as const;
    case "thread": return "search.groups.threads" as const;
    case "bot_session": return "search.groups.bot_sessions" as const;
    case "bot_content": return "search.groups.bot_content" as const;
    case "team_content": return "search.groups.team_content" as const;
  }
}

function rowTestIdKind(kind: SearchResultKind): string {
  if (kind === "content") return "session";
  return kind;
}

function ResultIcon(props: UiContext & { result: () => SearchResult }) {
  const kind = () => props.result().kind;
  const bot = () => {
    const id = props.result().botId;
    return id ? (props.store.botById(id) ?? { bot_id: id, name: props.result().title }) : null;
  };
  const channelMembers = () => {
    const cid = props.result().channelId;
    const ch = cid ? props.store.teamChannels().find((entry) => entry.channel_id === cid) : null;
    if (!ch) return [];
    return ch.member_bot_ids.map((id) => props.store.botById(id) ?? { bot_id: id, name: id });
  };
  return (
    <>
      <If when={(kind() === "bot" || kind() === "bot_session" || kind() === "bot_content") && bot() !== null}>
        <BotAvatar bot={bot()!} sizePx={18} />
      </If>
      <If when={kind() === "channel" && channelMembers().length > 0}>
        <GroupAvatarStack members={channelMembers()} size={18} />
      </If>
      <If when={kind() === "channel" && channelMembers().length === 0}>
        <Icon name="users" size={16} color={token("muted-foreground")} />
      </If>
      <If when={kind() === "thread" || kind() === "team_content"}>
        <Icon name="users" size={15} color={token("muted-foreground")} />
      </If>
      <If when={kind() === "workspace"}>
        <Icon name="folder-closed" size={16} color={token("muted-foreground")} />
      </If>
      <If when={kind() === "task"}>
        <Icon name="list-checks" size={16} color={token("primary")} />
      </If>
      <If when={kind() === "action"}>
        <Icon name={(props.result().iconName ?? "zap") as Parameters<typeof Icon>[0]["name"]} size={16} color={token("primary")} />
      </If>
      <If when={kind() === "command"}>
        <Icon name="terminal" size={16} color={token("muted-foreground")} />
      </If>
      <If when={kind() === "session" || kind() === "content" || ((kind() === "bot" || kind() === "bot_session" || kind() === "bot_content") && bot() === null)}>
        <Icon name="message-square" size={16} color={token("muted-foreground")} />
      </If>
    </>
  );
}

function ResultLine(props: UiContext & { result: () => SearchResult }) {
  return (
    <View class="min-w-0 flex-1 flex-row items-center gap-2">
      <ResultIcon {...props} result={props.result} />
      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-sm text-foreground">
        {props.result().title}
      </Text>
      <If when={Boolean(props.result().detail)}>
        <Text style={{ numberOfLines: 1 }} class="min-w-0 max-w-60 shrink-0 text-right text-xs text-muted-foreground">
          {props.result().detail}
        </Text>
      </If>
      <If when={Boolean(props.result().shortcut)}>
        <ShortcutBadge combo={props.result().shortcut!} />
      </If>
    </View>
  );
}

function SearchGroupHeader(props: { item: () => Extract<SearchListItem, { kind: "header" }> }) {
  return (
    <Text
      testID={`search-${props.item().group}-header`}
      class="h-6 px-4 text-xs font-medium leading-6 text-muted-foreground"
    >
      {props.item().label}
    </Text>
  );
}

function SearchResultButton(props: UiContext & {
  item: () => Extract<SearchListItem, { kind: "row" }>;
  selected: () => boolean;
  onChoose: (result: SearchResult) => void;
}) {
  const result = () => props.item().result;
  return (
    <Button
      testID={`search-${rowTestIdKind(result().kind)}-${props.item().index}`}
      selected={props.selected()}
      class="mx-2 rounded-md px-2 py-1.5 hover:bg-accent/50 selected:bg-accent"
      onPress={() => props.onChoose(result())}
    >
      <If when={!result().snippet}>
        <ResultLine {...props} result={result} />
      </If>
      <If when={Boolean(result().snippet)}>
        <View class="gap-0.5">
          <ResultLine {...props} result={result} />
          <View class="min-w-0 flex-1 flex-row items-center pl-6">
            <Text style={{ numberOfLines: 1 }} class="max-w-[45%] shrink-0 text-xs text-muted-foreground">
              {result().snippet?.before}
            </Text>
            <Text class="shrink-0 rounded-sm bg-accent px-0.5 text-xs text-foreground">
              {result().snippet?.hit}
            </Text>
            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-muted-foreground">
              {result().snippet?.after}
            </Text>
          </View>
        </View>
      </If>
    </Button>
  );
}

function KeyHint(props: { keys: string[]; label: string }) {
  return (
    <View class="flex-row items-center gap-1.5">
      <Each of={props.keys}>
        {(key) => (
          <Text class="rounded border border-border bg-accent/50 px-1 py-0.5 text-[10px] text-muted-foreground">
            {key()}
          </Text>
        )}
      </Each>
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
    </View>
  );
}

export function SearchPopup(props: UiContext & {
  onClose: () => void;
  onNavigate?: () => void;
  actions?: readonly AppPaletteAction[];
}) {
  const query = signal("");
  const activeTab = signal<UnifiedSearchTab>("all");
  const selected = linkedSignal(() => {
    void query();
    void activeTab();
    return 0;
  });
  const hasContentQuery = computed(() => Array.from(query().trim()).length >= 2);
  const content = linkedSignal<{ query: string; hits: SessionContentHit[] }>(() => {
    void hasContentQuery();
    return { query: "", hits: [] };
  });
  const teamContent = linkedSignal<{ query: string; hits: TeamMessageSearchHit[] }>(() => {
    void hasContentQuery();
    return { query: "", hits: [] };
  });
  let input: InputRef | undefined;
  let list: ListRef | undefined;

  const activeTabs = () => UNIFIED_SEARCH_TABS as readonly string[];

  const results = (): SearchResult[] => {
    const q = query();
    const sessionHits = content().query === q ? content().hits : [];
    const teamHits = teamContent().query === q ? teamContent().hits : [];
    return buildUnifiedSearchResults({
      query: q,
      tab: activeTab(),
      cwd: props.store.cwd(),
      sessions: props.store.sessions(),
      workspaces: props.store.workspaces(),
      tasks: props.store.allTasks(),
      bots: props.store.bots(),
      channels: props.store.teamChannels(),
      threadsByChannel: props.store.teamThreads(),
      contentHits: sessionHits,
      teamHits,
      commands: props.store.pluginCommands().map((command) => ({
        instance: command.instance,
        title: command.title,
        commandId: command.command.id,
      })),
      actions: props.actions,
    });
  };

  const groupOrder = (): readonly SearchResultKind[] => ([
    "action",
    "workspace",
    "session",
    "task",
    "bot",
    "channel",
    "thread",
    "bot_session",
    "content",
    "bot_content",
    "team_content",
    "command",
  ] as const);

  const groups = () => groupOrder()
    .map((kind) => ({ kind, results: results().filter((result) => result.kind === kind) }))
    .filter((group) => group.results.length > 0);

  const items = () => {
    const rows: SearchListItem[] = [];
    let index = 0;
    for (const group of groups()) {
      rows.push({
        id: `header:${group.kind}`,
        kind: "header",
        group: group.kind,
        label: tCount(groupLabelKey(group.kind), group.results.length),
      });
      for (const result of group.results) {
        rows.push({ id: `row:${result.kind}:${result.id}`, kind: "row", result, index });
        index += 1;
      }
    }
    return rows;
  };

  const listHeight = () => items().reduce((height, item) =>
    height + (item.kind === "header" ? 28 : item.result.snippet ? 52 : 34), items().length === 0 ? 64 : 8
  );

  const choose = (result: SearchResult) => {
    props.onClose();
    if (result.kind === "action" && result.actionId) {
      const target = props.actions?.find((item) => item.id === result.actionId);
      target?.run();
      return;
    }
    props.onNavigate?.();
    if (result.kind === "session" || result.kind === "content" || result.kind === "bot_session" || result.kind === "bot_content") {
      props.store.openSession(result.sessionId ?? result.id);
    } else if (result.kind === "workspace") {
      props.store.newTaskInWorkspace(result.path);
    } else if (result.kind === "task" && result.taskId) {
      void props.store.openTasksWorkspace("all", result.taskId);
    } else if (result.kind === "bot" && result.botId) {
      props.store.openBotContact(result.botId);
    } else if ((result.kind === "channel" || result.kind === "thread" || result.kind === "team_content") && result.channelId) {
      void props.store.openTeamChannel(result.channelId, result.threadId ?? null, result.messageId ?? null);
    } else if (result.pluginInstance && result.commandId) {
      props.store.runPluginCommand(result.pluginInstance, result.commandId);
    }
  };

  const setTab = (value: string) => {
    activeTab.set(value as UnifiedSearchTab);
    input?.focus();
  };

  effect(() => {
    query();
    activeTab();
    list?.scrollToOffset({ offset: 0, animated: false });
  });

  effect(() => {
    const value = query();
    if (Array.from(value.trim()).length < 2) return;
    let cancelled = false;
    const timer = setTimeout(() => {
      void props.store.searchSessionContent(value).then((hits) => {
        if (!cancelled) content.set({ query: value, hits });
      }, () => {
        if (!cancelled) content.set({ query: value, hits: [] });
      });
      void props.store.searchTeamMessages(value, 25).then((hits) => {
        if (!cancelled) teamContent.set({ query: value, hits });
      }, () => {
        if (!cancelled) teamContent.set({ query: value, hits: [] });
      });
    }, 250);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  });

  effect(() => {
    const selectedId = results()[selected()]?.id;
    const index = items().findIndex((item) => item.kind === "row" && item.result.id === selectedId);
    if (index < 0) return;
    const frame = requestAnimationFrame(() => list?.scrollToIndex({ index, viewPosition: 0.5, animated: false }));
    return () => cancelAnimationFrame(frame);
  });

  effect(() => keymap.bind({
    up: () => selected.update((index) => nextSearchSelection(index, -1, results().length)),
    down: () => selected.update((index) => nextSearchSelection(index, 1, results().length)),
    tab: () => setTab(nextUnifiedSearchTab(activeTab(), 1)),
    "shift+tab": () => setTab(nextUnifiedSearchTab(activeTab(), -1)),
    escape: props.onClose,
  }, { when: "always" }));

  return (
    <Dialog
      open
      animation="fade"
      backdropClass="bg-popover/80"
      backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
      testID="global-search-dialog"
      class="mx-auto mt-[120px] w-[600px] max-w-[90%] overflow-hidden rounded-xl border border-border bg-popover/95 shadow-xl"
      style={FLOATING_GLASS_STYLE}
    >
      <View class="h-12 flex-row items-center gap-2 border-b border-border px-4">
        <Icon name="search" size={16} color={token("muted-foreground")} />
        <Input
          ref={(value) => { input = value; }}
          testID="global-search-input"
          autoFocus
          value={query()}
          onChange={({ value }) => query.set(value)}
          onSubmit={() => {
            const result = results()[selected()];
            if (result) choose(result);
            else props.onClose();
          }}
          placeholder={t("search.placeholder_unified")}
          returnKeyType="search"
          submitBehavior="submit"
          class="min-w-0 flex-1 px-0 py-0 text-sm text-foreground selection:bg-foreground placeholder:text-muted-foreground"
        />
        <If when={query().length > 0}>
          <Button
            testID="global-search-clear"
            accessibilityLabel={t("search.clear_label")}
            class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-accent"
            onPress={() => {
              query.set("");
              input?.focus();
            }}
          >
            <Icon name="x" size={14} color={token("muted-foreground")} />
          </Button>
        </If>
      </View>
      <View class="flex-row items-center gap-1 border-b border-border px-3 py-1.5">
        <Each of={activeTabs()} key={(value) => value}>
          {(value) => {
            const label = () => t(`search.tabs.${value()}` as Parameters<typeof t>[0]);
            return (
              <Button
                testID={`search-tab-${value()}`}
                selected={activeTab() === value()}
                accessibilityLabel={label()}
                class="h-6 flex-row items-center justify-center rounded-md px-2.5 hover:bg-accent/50 selected:bg-accent"
                onPress={() => setTab(value())}
              >
                <Text class={activeTab() === value() ? "text-xs text-foreground" : "text-xs text-muted-foreground"}>
                  {label()}
                </Text>
              </Button>
            );
          }}
        </Each>
      </View>
      <List
        ref={(value) => { list = value; }}
        testID="global-search-results"
        each={items()}
        keyExtractor={(item) => item.id}
        estimatedItemSize={34}
        style={{ height: Math.min(360, listHeight()) }}
        contentClass="py-1"
        empty={<Text class="px-3 py-6 text-center text-sm text-muted-foreground">{t("search.no_results")}</Text>}
      >
        {(item) => (
          <>
            <If when={item().kind === "header"}>
              <SearchGroupHeader item={() => item() as Extract<SearchListItem, { kind: "header" }>} />
            </If>
            <If when={item().kind === "row"}>
              <SearchResultButton
                {...props}
                item={() => item() as Extract<SearchListItem, { kind: "row" }>}
                selected={() => {
                  const current = item();
                  return current.kind === "row" && results()[selected()]?.id === current.result.id;
                }}
                onChoose={choose}
              />
            </If>
          </>
        )}
      </List>
      <View testID="search-key-hints" class="h-10 flex-row items-center gap-4 border-t border-border px-4">
        <KeyHint keys={["Up", "Down"]} label={t("search.hints.select")} />
        <KeyHint keys={["Enter"]} label={t("search.hints.open")} />
        <KeyHint keys={["Tab"]} label={t("search.hints.filter")} />
        <KeyHint keys={["Esc"]} label={t("search.hints.close")} />
      </View>
    </Dialog>
  );
}
