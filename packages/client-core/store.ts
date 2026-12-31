import { batch, signal } from "nsh";
import {
  DaemonAgent,
  type DaemonAgentOptions,
  type DaemonConnectionState,
  type DaemonTarget,
  type DeviceCodePollResult,
  type DeviceCodeStartResponse,
  type DirectoryListing,
  type LanConnectionStatus,
  type RelayAuthProviders,
  type RelayConnectionStatus,
  type RelayDeviceInfo,
  type RemoteDeviceInput,
  type RemoteDeviceRecord,
  type RemoteDiscoveryResult,
} from "./daemon-client";
import { t, type MessageKey } from "./i18n";
import {
  AppConfig,
  ApprovalDecision,
  Assignment,
  AssignmentEvent,
  BotMemoryInspection,
  BotMemorySaveResult,
  BotParticipation,
  BotProfile,
  BotSkillInfo,
  BrowserConfig,
  CodeMode,
  DesktopConfig,
  ChatItem,
  ComposerImage,
  ConnectionTestResult,
  ContextBreakdown,
  ContextUsage,
  DeveloperConfig,
  DispatchProvenance,
  DispatchSessionState,
  EditDiff,
  ExpertStreamUpdate,
  HeldDisposition,
  HeroEffectId,
  HistorySearchConfig,
  GitCommitInfo,
  GitDiffSnapshot,
  GitPrDraft,
  GitPrFailedLogs,
  GitPrStatus,
  GitPushResult,
  GitStatusSnapshot,
  GitSyncResult,
  HooksConfig,
  LspConfig,
  LspServerConfig,
  LspServerStatus,
  McpServerRecord,
  McpServerUpsertInput,
  MessageDelivery,
  ModelRegistryInfo,
  NoteItem,
  Payload,
  PendingApproval,
  PendingImage,
  PendingQuestion,
  PermissionFileSnapshot,
  PermissionSettings,
  PermissionsStateSnapshot,
  PluginConfigItem,
  PluginContributionConflict,
  PluginPackageInfo,
  PluginCommand,
  PluginRuntimeContributions,
  PluginMarketplacePackage,
  PluginMarketplaceCatalog,
  PluginMarketplacePreview,
  PluginMarketplaceSource,
  PluginRuntimeState,
  PluginScope,
  PluginServiceSnapshot,
  PluginSkillInfo,
  SkillAction,
  PlatformSandboxStatus,
  ProcessSample,
  ProjectHooksNotice,
  RetryStatus,
  RightPanelRequest,
  Routine,
  RoutineChannel,
  RoutineRun,
  RoutineRunStatus,
  SandboxConfig,
  SecurityConfig,
  SideQuestionSessionState,
  SideQuestionToolItem,
  SideQuestionTurn,
  SubagentSaveInput,
  SubagentsSnapshot,
  TaskDispatchResult,
  TaskReviewAcceptAction,
  TaskReviewAcceptResult,
  TaskWorktreePrepareResult,
  TeamChannel,
  TeamMessage,
  TeamMessageSearchHit,
  TeamSendOutcome,
  TeamStreamUpdate,
  Task,
  TaskAttachment,
  TaskComment,
  TeamThread,
  ProviderConfig,
  ProviderCredentialStatus,
  WorkspaceContextInfo,
  QueueItem,
  QueueState,
  SessionConfiguration,
  SessionContentHit,
  SessionMeta,
  WorkspaceMeta,
  SubagentView,
  JobSummary,
  TodoItem,
  ToolItem,
  TurnState,
  UserItem,
  UsageReport,
  UsageReportQueryParams,
  UsageRequestLogPage,
  UsageRequestLogQueryParams,
  WorktreeFileDiff,
  WorktreeMergeResult,
  WorktreePruneResult,
  WorktreeStatus,
  errorMessage,
  eventKind,
  skillActionScope,
  skillScopeKey,
} from "./protocol";
import { oppositeDelivery, parseSlashCommand, permissionsForMode } from "./commands";
import { composerImage, imageDataUrl, updateImageMentionsAfterRemoval } from "./media";
import { PluginThemeDefinition } from "./themes";
import { PluginSequencer, pluginInstance, validatePluginEnvelope } from "./plugins/runtime";
import { pluginProviderConfigs } from "./plugins/providers";
import {
  DesktopNotificationBridge,
  type NotificationTarget,
  compactNotificationBody,
  notificationIdForTarget,
} from "./notifications";
import { normalizeWorkspacePathKey, sessionWorkspacePath, workspaceIdentityKey } from "./paths";

export interface UnreadRoutineAlert {
  routineId: string;
  routineName: string;
  botId: string | null;
  cwd: string | null;
  sessionId: string | null;
  channel: RoutineChannel;
  status: RoutineRunStatus;
  count: number;
  updatedAtMs: number;
}

export type NeedsYouItem =
  | {
      kind: "approval";
      id: string;
      sessionId: string;
      sessionTitle: string;
      cwd: string | null;
      botId: string | null;
      botName: string | null;
      channelId: string | null;
      approval: PendingApproval;
      dispatchProvenance?: DispatchProvenance | null;
      urgent: boolean;
    }
  | {
      kind: "question";
      id: string;
      sessionId: string;
      sessionTitle: string;
      cwd: string | null;
      botId: string | null;
      botName: string | null;
      channelId: string | null;
      question: PendingQuestion;
      dispatchProvenance?: DispatchProvenance | null;
      urgent: boolean;
    }
  | {
      kind: "task";
      id: string;
      task: Task;
      channelName: string | null;
      urgent: boolean;
    }
  | {
      kind: "routine";
      id: string;
      alert: UnreadRoutineAlert;
      urgent: boolean;
    };

let generatedId = 0;

const EMPTY_QUEUE: QueueState = { pending: [], steer: [], paused: null, held: null };
const SKILL_REQUEST_TIMEOUT_MS = 15000;

type PendingSubmission = {
  text: string;
  files: string[];
  skills: string[];
  referencedSessions?: string[];
  images: PendingImage[];
  delivery: MessageDelivery;
  taskForBinding?: Task;
};

export interface OptimisticUserEntry {
  tempId: string;
  sessionId: string | null;
  item: UserItem;
  fromHero: boolean;
}

type PendingSkillQuery = {
  key: string;
  revision: number;
  timer: ReturnType<typeof setTimeout>;
  resolve: (snapshot: PluginServiceSnapshot | null) => void;
};

type PendingSkillAction = {
  key: string;
  revision: number;
  rollback?: { path: string; enabled: boolean };
  timer: ReturnType<typeof setTimeout>;
  resolve: () => void;
  reject: (error: Error) => void;
};

export type SessionImageStatus = "loading" | "loaded" | "error";

export class AgentStore {
  readonly agent: DaemonAgent;
  readonly cwd;
  readonly localCwd = signal<string>("");
  readonly remoteDeviceId = signal<string | null>(null);
  readonly heroCwd = signal<string | null>(null);
  readonly heroRemoteDeviceId = signal<string | null>(null);
  readonly heroWorktree = signal(false);
  readonly worktrees = signal<WorktreeStatus[]>([]);
  readonly worktreeBusy = signal<string | null>(null);
  readonly worktreePruning = signal(false);
  readonly worktreeNotice = signal("");
  readonly worktreeError = signal("");
  readonly taskWorktrees = signal<Record<string, WorktreeStatus | null>>({});
  readonly taskWorktreeDiffs = signal<Record<string, WorktreeFileDiff>>({});
  readonly taskWorktreeBusy = signal<string | null>(null);
  readonly taskWorktreeNotice = signal("");
  readonly taskWorktreeError = signal("");
  readonly draft = signal("");
  readonly draftFiles = signal<string[]>([]);
  readonly draftSkills = signal<string[]>([]);
  readonly draftSessions = signal<string[]>([]);
  readonly draftExpertBotId = signal<string | null>(null);
  readonly draftImages = signal<ComposerImage[]>([]);
  readonly threadSearchOpen = signal(false);
  readonly sessions = signal<SessionMeta[]>([]);
  readonly archivedSessions = signal<SessionMeta[]>([]);
  readonly mcpServers = signal<McpServerRecord[]>([]);
  readonly mcpLoading = signal(false);
  readonly mcpError = signal("");
  readonly workspaceContext = signal<WorkspaceContextInfo | null>(null);
  readonly workspaceContextLoading = signal(false);
  readonly workspaceContextError = signal("");
  readonly workspaces = signal<WorkspaceMeta[]>([]);
  readonly bots = signal<BotProfile[]>([]);
  readonly workMode = signal<"project" | "bot">("project");
  readonly heroBotId = signal<string | null>(null);
  readonly heroGlobal = signal(false);
  readonly botMainSessions = signal<Record<string, string>>({});
  readonly botMemories = signal<Record<string, BotMemoryInspection>>({});
  readonly botSkills = signal<Record<string, BotSkillInfo[]>>({});
  readonly botParticipations = signal<Record<string, BotParticipation[]>>({});
  readonly expertStreams = signal<Record<string, ExpertStreamUpdate>>({});
  readonly dispatchStates = signal<Record<string, DispatchSessionState>>({});
  readonly botPromptHistory = signal<Record<string, string[]>>({});
  readonly botSetupBanner = signal<{ botId: string; sessionId: string | null; previousPrompt: string; botName: string } | null>(null);
  readonly routines = signal<Record<string, Routine[]>>({});
  readonly allRoutines = signal<Routine[]>([]);
  readonly routineRuns = signal<Record<string, RoutineRun[]>>({});
  readonly recentRoutineRuns = signal<RoutineRun[]>([]);
  readonly routineRunning = signal<Record<string, boolean>>({});
  readonly routinesWorkspaceOpen = signal(false);
  readonly needsYouOpen = signal(false);
  readonly unreadSessions = signal<Record<string, number>>({});
  readonly unreadRoutines = signal<Record<string, UnreadRoutineAlert>>({});
  readonly appForeground = signal(true);
  readonly notifications: DesktopNotificationBridge;
  readonly teamChannels = signal<TeamChannel[]>([]);
  readonly activeTeamChannelId = signal<string | null>(null);
  readonly activeTeamThreadId = signal<string | null>(null);
  readonly tasksWorkspaceOpen = signal(false);
  readonly tasksWorkspaceChannelFilter = signal<string>("all");
  readonly tasksWorkspaceCwdFilter = signal<string>("all");
  readonly activeTaskDetailId = signal<string | null>(null);
  readonly taskComments = signal<Record<string, TaskComment[]>>({});
  private readonly attachmentDataUrlCache = signal<Record<string, string>>({});
  private readonly pendingAttachmentLoads = new Set<string>();
  readonly teamThreads = signal<Record<string, TeamThread[]>>({});
  readonly teamMessages = signal<Record<string, TeamMessage[]>>({});
  readonly tasks = signal<Record<string, Task[]>>({});
  readonly teamSending = signal<Record<string, boolean>>({});
  readonly teamStreams = signal<Record<string, TeamStreamUpdate>>({});
  readonly teamUnread = signal<Record<string, number>>({});
  readonly teamMemories = signal<Record<string, BotMemoryInspection>>({});
  readonly teamAssignments = signal<Record<string, Assignment[]>>({});
  readonly assignmentEvents = signal<Record<string, AssignmentEvent[]>>({});
  readonly teamHighlightMessageId = signal<string | null>(null);
  readonly teamPanelTab = signal<"board" | "activity" | "routines" | "memory">("board");
  readonly botInspectorTab = signal<"profile" | "capabilities" | "memory" | "routines">("profile");
  readonly memoryTargetFile = signal<{ owner: string; file: string; nonce: number } | null>(null);
  readonly teamError = signal("");
  private readonly sessionChannels = signal<Record<string, string>>({});
  private readonly teamRefreshSeq = new Map<string, number>();
  readonly botSyncBusy = signal(false);
  readonly botSyncNotice = signal("");
  private pendingBotMainSession: string | null = null;
  private desiredBotId: string | null = null;
  readonly current = signal<string | null>(null);
  readonly currentTitle = signal(t("store.new_task"));
  readonly currentModel = signal("");
  readonly items = signal<Record<string, ChatItem[]>>({});
  readonly turns = signal<Record<string, TurnState[]>>({});
  readonly running = signal<Record<string, boolean>>({});
  readonly approvals = signal<Record<string, PendingApproval[]>>({});
  readonly questions = signal<Record<string, PendingQuestion | null>>({});
  readonly queues = signal<Record<string, QueueState>>({});
  readonly configurations = signal<Record<string, SessionConfiguration>>({});
  readonly heroConfiguration = signal<SessionConfiguration>({
    providerId: null,
    modelId: null,
    reasoningLevel: null,
    permissions: permissionsForMode("auto"),
    planEnabled: false,
  });
  readonly errors = signal<Record<string, string>>({});
  readonly contextUsage = signal<Record<string, ContextUsage>>({});
  readonly contextBreakdowns = signal<Record<string, ContextBreakdown>>({});
  readonly outputRate = signal<Record<string, number>>({});
  readonly expandedItems = signal<Record<string, boolean>>({});
  readonly expandedTurns = signal<Record<string, boolean>>({});
  readonly copiedItems = signal<Record<string, boolean>>({});
  readonly fileSearchResults = signal<{ query: string; results: string[] }>({ query: "", results: [] });
  readonly todos = signal<Record<string, TodoItem[]>>({});
  readonly jobs = signal<Record<string, JobSummary[]>>({});
  readonly sessionChanges = signal<Record<string, Record<string, EditDiff>>>({});
  readonly retrying = signal<Record<string, RetryStatus | null>>({});
  readonly hookRunning = signal<Record<string, { event: string; label: string } | null>>({});
  readonly projectHooks = signal<Record<string, ProjectHooksNotice | null>>({});
  readonly subagents = signal<Record<string, SubagentView>>({});
  private agentFinishSeq = 0;
  readonly rightPanelRequest = signal<RightPanelRequest | null>(null);
  readonly pendingTeamMention = signal<{ channelId: string; botId: string; label: string; nonce: number } | null>(null);
  readonly config = signal<AppConfig | null>(null);
  readonly gitStatus = signal<GitStatusSnapshot | null>(null);
  readonly gitDiff = signal<GitDiffSnapshot | null>(null);
  readonly gitBranches = signal<string[]>([]);
  readonly gitPrStatus = signal<GitPrStatus | null>(null);
  readonly prCiDiagnosing = signal(false);
  readonly gitActionBusy = signal(false);
  readonly gitActionError = signal("");
  readonly gitActionNotice = signal("");
  private gitPrStatusSeq = 0;
  readonly providerCredentials = signal<Record<string, ProviderCredentialStatus>>({});
  readonly testResults = signal<Record<string, ConnectionTestResult>>({});
  readonly testingProviders = signal<Record<string, boolean>>({});
  readonly modelInfo = signal<Record<string, ModelRegistryInfo | null>>({});
  readonly globalError = signal("");
  readonly pluginPackages = signal<PluginPackageInfo[]>([]);
  readonly pluginCatalog = signal<Record<string, PluginMarketplacePackage[]>>({});
  readonly pluginMarketplaces = signal<PluginMarketplaceSource[]>([]);
  readonly activePluginMarketplace = signal("official");
  readonly pluginMarketplaceLoading = signal<Record<string, boolean>>({});
  readonly pluginMarketplaceErrors = signal<Record<string, string>>({});
  readonly pluginMarketplaceInstalling = signal<{ sourceId: string; packageId: string } | null>(null);
  readonly pluginConflicts = signal<PluginContributionConflict[]>([]);
  private readonly pluginConfigPending = new Map<string, {
    resolve: (value: unknown) => void;
    reject: (error: unknown) => void;
  }>();
  private pluginConfigSeq = 0;
  private readonly pluginSecretPending = new Map<string, {
    resolve: (value: unknown) => void;
    reject: (error: unknown) => void;
  }>();
  private pluginSecretSeq = 0;
  readonly pluginRuntimeContributions = signal<PluginRuntimeContributions>({});
  readonly pluginRuntime = signal<Record<string, PluginRuntimeState>>({});
  readonly pluginOrder = signal<string[]>([]);
  readonly pluginNavigation = signal<string | null>(null);
  readonly pluginLogs = signal<Record<string, unknown[]>>({});
  readonly pluginThemes = signal<PluginThemeDefinition[]>([]);
  readonly skillSnapshots = signal<Record<string, PluginServiceSnapshot>>({});
  readonly skillLoading = signal<Record<string, boolean>>({});
  readonly skillErrors = signal<Record<string, string>>({});
  readonly skillMutations = signal<Record<string, boolean>>({});
  private readonly skillQueries = new Map<string, PendingSkillQuery>();
  private readonly skillLatestQueries = new Map<string, string>();
  private readonly skillActions = new Map<string, PendingSkillAction>();
  private readonly skillRevisions = new Map<string, number>();
  private skillRequestSeq = 0;
  readonly sandboxStatusState = signal<PlatformSandboxStatus | null>(null);
  readonly sideQuestions = signal<Record<string, SideQuestionSessionState>>({});
  private sideSeq = 0;
  readonly lspStatusState = signal<LspServerStatus[]>([]);
  readonly lspStatusLoading = signal(false);
  readonly themeError = signal("");
  readonly relayStatus = signal<RelayConnectionStatus | null>(null);
  readonly relayDevices = signal<RelayDeviceInfo[]>([]);
  readonly relayBusy = signal(false);
  readonly relayError = signal("");
  readonly lanStatus = signal<LanConnectionStatus | null>(null);
  readonly lanBusy = signal(false);
  readonly lanError = signal("");
  readonly connectionState = signal<DaemonConnectionState>("idle");
  readonly connectionError = signal("");
  readonly activeDevice = signal<RelayDeviceInfo | null>(null);
  readonly switchingDevice = signal(false);
  readonly remoteDevices = signal<RemoteDeviceRecord[]>([]);
  readonly remoteDiscovery = signal<RemoteDiscoveryResult>({
    ssh_hosts: [],
    wsl_distros: [],
    docker_containers: [],
  });
  readonly remoteDevicesBusy = signal(false);
  readonly remoteDevicesError = signal("");
  readonly usageReport = signal<UsageReport | null>(null);
  readonly usageLoading = signal(false);
  readonly usageError = signal("");
  readonly usageRequestLog = signal<UsageRequestLogPage | null>(null);
  readonly usageLogLoading = signal(false);
  readonly quotasRefreshing = signal(false);
  readonly permissionsState = signal<PermissionsStateSnapshot | null>(null);
  readonly permissionsLoading = signal(false);
  readonly permissionsError = signal("");
  readonly subagentsSnapshot = signal<SubagentsSnapshot | null>(null);
  readonly subagentsLoading = signal(false);
  readonly subagentsError = signal("");
  readonly remoteProviderPresets = signal<unknown[] | null>(null);
  readonly providerPresetsLoading = signal(false);
  readonly providerPresetsError = signal("");
  readonly optimisticUser = signal<OptimisticUserEntry | null>(null);
  readonly loadingSessionId = signal<string | null>(null);
  private cachedSwitchTimer: ReturnType<typeof setTimeout> | null = null;
  private bubbleLaunches = new Map<string, { fromHero: boolean; atMs: number }>();
  private rowKeyAliases = new Map<string, string>();
  private remoteDevicePollTimer: ReturnType<typeof setTimeout> | null = null;
  private autoOpen = true;
  private heroModelDirty = false;
  private pendingSubmission: PendingSubmission | null = null;
  private activeTurns = new Map<string, string>();
  private configuredSessions = new Set<string>();
  private readonly imageSources = signal<Record<string, string>>({});
  private readonly imageSourcesPending = new Set<string>();
  private started = false;
  private pendingConfigSaves = 0;
  private readyResolvers: Array<() => void> = [];
  private themeLoadId = 0;
  private pluginGeneration = 0;
  private pluginSequencers = new Map<string, { epoch: number; sequences: PluginSequencer }>();
  private rateSession: string | null = null;
  private rateStartedAt = 0;
  private rateCharacters = 0;
  private rateRenderedAt = 0;
  private isSnapshotBatch = false;
  private pendingOpenSessionId: string | null = null;
  private pendingNewSessions: { botId: string | null }[] = [];
  private readonly notifiedRequests = new Set<string>();
  private pendingTextDeltas = new Map<
    string,
    {
      sessionId: string;
      agentId: string | null;
      runId: string | null;
      itemId: string;
      field: "text" | "detail" | "output";
      chunks: string[];
    }
  >();
  private textDeltaTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    selftest = false,
    selftestUntrusted = false,
    options?: DaemonAgentOptions & { onCriticalAttention?: () => void },
  ) {
    this.agent = new DaemonAgent(null, selftest, selftestUntrusted, options);
    this.notifications = new DesktopNotificationBridge(!selftest, options?.onCriticalAttention);
    this.cwd = signal(this.agent.cwd);
    if (this.agent.cwd && this.agent.cwd !== ".") this.localCwd.set(this.agent.cwd);
    let registeringConnectionListener = true;
    this.agent.onConnectionChange((state, error) => {
      const nextError = error ?? "";
      if (registeringConnectionListener) {
        this.connectionState.set(state);
        this.connectionError.set(nextError);
        return;
      }
      queueMicrotask(() => {
        this.connectionState.set(state);
        this.connectionError.set(nextError);
      });
    });
    registeringConnectionListener = false;
    this.agent.onCwdChange((next) => {
      if (next && next !== ".") {
        if (!this.localCwd()) this.localCwd.set(next);
        if (this.cwd() === ".") {
          this.cwd.set(next);
          this.remoteDeviceId.set(null);
        }
      }
      this.checkReady();
    });
  }

  private clearSessionStateForSwitch(): void {
    if (this.cachedSwitchTimer) {
      clearTimeout(this.cachedSwitchTimer);
      this.cachedSwitchTimer = null;
    }
    this.configuredSessions.clear();
    this.pendingOpenSessionId = null;
    this.loadingSessionId.set(null);
    this.pendingNewSessions = [];
    this.imageSources.set({});
    this.imageSourcesPending.clear();
    batch(() => {
      this.current.set(null);
      this.heroRemoteDeviceId.set(null);
      this.cwd.set(".");
      this.localCwd.set("");
      this.remoteDeviceId.set(null);
      this.currentTitle.set(t("store.new_task"));
      this.currentModel.set("");
      this.sessions.set([]);
      this.workspaces.set([]);
      this.bots.set([]);
      this.items.set({});
      this.turns.set({});
      this.running.set({});
      this.approvals.set({});
      this.questions.set({});
      this.queues.set({});
      this.configurations.set({});
      this.errors.set({});
      this.contextUsage.set({});
      this.contextBreakdowns.set({});
      this.todos.set({});
      this.jobs.set({});
      this.sessionChanges.set({});
      this.retrying.set({});
      this.hookRunning.set({});
      this.projectHooks.set({});
      this.subagents.set({});
      this.teamChannels.set([]);
      this.teamMessages.set({});
      this.teamStreams.set({});
      this.gitStatus.set(null);
      this.gitDiff.set(null);
      this.gitBranches.set([]);
      this.gitPrStatusSeq += 1;
      this.gitPrStatus.set(null);
      this.gitActionError.set("");
      this.gitActionNotice.set("");
      this.worktrees.set([]);
      this.globalError.set("");
    });
  }

  async connectTarget(target: DaemonTarget): Promise<void> {
    this.clearSessionStateForSwitch();
    await this.agent.switchTarget(target);
    if (!this.started) {
      this.start();
    }
    void this.loadTeamChannels();
  }

  async reconnectNow(): Promise<void> {
    await this.agent.reconnectNow();
  }

  async disconnect(): Promise<void> {
    await this.agent.disconnect();
  }

  refreshSessions(): void {
    this.command({ ListSessions: null });
    this.command({ ListWorkspaces: null });
    this.command({ ListBots: null });
  }

  compactSession(sessionId: string): void {
    this.command({ Compact: { session_id: sessionId, instruction: null } }, sessionId);
  }

  createSession(cwd?: string, botId?: string | null, worktree = false): void {
    const configuration = this.configuration();
    const targetCwd = cwd ?? (this.cwd() !== "." ? this.cwd() : "");
    const global = !targetCwd && !botId;
    const useWorktree = worktree && !global && !botId && Boolean(targetCwd);
    if (this.command({
      NewSession: {
        cwd: targetCwd,
        provider_id: configuration.providerId,
        model_id: configuration.modelId,
        reasoning_level: configuration.reasoningLevel,
        permissions: configuration.permissions,
        plan_enabled: configuration.planEnabled,
        bot_id: botId ?? null,
        global,
        ...(useWorktree ? { worktree: true } : {}),
      },
    })) {
      this.pendingNewSessions.push({ botId: botId ?? null });
    }
  }

  async refreshLanStatus(): Promise<void> {
    if (this.agent.currentTarget.kind !== "local") return;
    try {
      const status = await this.agent.lanStatus();
      this.lanStatus.set(status);
      this.lanError.set("");
    } catch (error) {
      this.lanError.set(error instanceof Error ? error.message : String(error));
    }
  }

  async setLanEnabled(enabled: boolean): Promise<void> {
    if (this.lanBusy()) return;
    this.lanBusy.set(true);
    this.lanError.set("");
    try {
      const status = enabled ? await this.agent.lanEnable() : await this.agent.lanDisable();
      this.lanStatus.set(status);
    } catch (error) {
      this.lanError.set(error instanceof Error ? error.message : String(error));
    } finally {
      this.lanBusy.set(false);
    }
  }

  async rotateLanToken(): Promise<void> {
    if (this.lanBusy()) return;
    this.lanBusy.set(true);
    this.lanError.set("");
    try {
      const status = await this.agent.lanRotateToken();
      this.lanStatus.set(status);
    } catch (error) {
      this.lanError.set(error instanceof Error ? error.message : String(error));
    } finally {
      this.lanBusy.set(false);
    }
  }

  private isReady(): boolean {
    return this.config() !== null && this.cwd() !== ".";
  }

  private checkReady(): void {
    if (!this.isReady() || this.readyResolvers.length === 0) return;
    const pending = this.readyResolvers.splice(0);
    for (const resolve of pending) resolve();
  }

  whenReady(timeoutMs = 5000): Promise<void> {
    if (this.isReady()) return Promise.resolve();
    return new Promise<void>((resolve) => {
      let settled = false;
      const done = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve();
      };
      const timer = setTimeout(done, timeoutMs);
      this.readyResolvers.push(done);
    });
  }

  start(): void {
    if (this.started) return;
    this.started = true;
    this.refreshSandboxStatus();
    this.refreshPluginMarketplaces();
    if (this.agent.getTarget().kind === "local") {
      void this.refreshRelayStatus();
    }
    void this.refreshRemoteDevices();
    void this.loadTeamChannels();
    void this.agent.listen((raw) => {
      try {
        const events = JSON.parse(raw);
        const snapshotBatch = Array.isArray(events)
          && events.some((event) => eventKind(event)[0] === "ConversationSnapshot");
        batch(() => {
          this.isSnapshotBatch = snapshotBatch;
          try {
            for (const event of events) this.reduce(event);
          } finally {
            this.isSnapshotBatch = false;
          }
        });
      } catch (error) {
        this.globalError.set(t("store.error.event_parse", { error: errorMessage(error) }));
      }
    });
    this.agent.onRoutineRunFinished((routine, run) => {
      this.handleRoutineRunFinished(routine as Routine, run as RoutineRun);
    });
    this.agent.onRoutinesUpdated(() => {
      void this.refreshAllRoutineCaches();
    });
    this.agent.onTeamUpdated((channelId) => {
      void this.loadTeamChannels();
      void this.loadAllTasks();
      void this.loadAllRoutines();
      const detailId = this.activeTaskDetailId();
      if (detailId) {
        void this.loadTaskComments(detailId);
        void this.loadTaskWorktreeStatus(detailId);
      }
      if (channelId) {
        if (this.activeTeamChannelId() === channelId && this.workMode() === "bot") {
          void this.refreshTeamChannel(channelId, this.activeTeamThreadId());
        } else {
          this.teamUnread.update((all) => ({
            ...all,
            [channelId]: (all[channelId] ?? 0) + 1,
          }));
        }
      }
    });
    this.agent.onTeamStream((update) => {
      if (update.session_id) {
        this.sessionChannels.update((all) =>
          all[update.session_id!] === update.channel_id
            ? all
            : { ...all, [update.session_id!]: update.channel_id },
        );
      }
      const key = this.teamRoomKey(update.channel_id, update.thread_id ?? null);
      this.teamStreams.update((all) => {
        if (!update.running) {
          if (!(key in all)) return all;
          const next = { ...all };
          delete next[key];
          return next;
        }
        return { ...all, [key]: update };
      });
    });
    this.agent.onExpertStream((update) => {
      this.expertStreams.update((all) => {
        if (!update.running) {
          if (!(update.session_id in all)) return all;
          const next = { ...all };
          delete next[update.session_id];
          return next;
        }
        return { ...all, [update.session_id]: update };
      });
    });
    this.agent.onDispatchState((state) => {
      this.applyDispatchState(state);
    });
    void this.agent.listenPlugins((raw) => {
      try {
        const message = JSON.parse(raw);
        if (!validatePluginEnvelope(message)) throw new Error(t("store.error.invalid_plugin_envelope"));
        const instance = message.instance;
        let sequencer = this.pluginSequencers.get(instance);
        if (!sequencer || message.epoch > sequencer.epoch) {
          sequencer = { epoch: message.epoch, sequences: new PluginSequencer() };
          this.pluginSequencers.set(instance, sequencer);
        }
        if (message.epoch < sequencer.epoch || !sequencer.sequences.accept(message.stream, message.sequence)) return;
        if (message.kind === "runtime") {
          const runtime = message.body as PluginRuntimeState;
          const current = this.pluginRuntime()[instance];
          if (current && (current.epoch > runtime.epoch ||
            (current.epoch === runtime.epoch && current.generation > runtime.generation))) return;
          this.pluginRuntime.update((instances) => ({ ...instances, [instance]: runtime }));
          if (runtime.state === "active" || runtime.state === "failed" || runtime.state === "stopped") {
            void this.loadPluginThemes(this.pluginPackages());
          }
          if (runtime.state === "failed") this.globalError.set(t("store.error.plugin_runtime", { message: runtime.message ?? t("store.error.unknown") }));
        } else if (message.kind === "host.action") {
          const action = message.body as Record<string, any>;
          if (action.name === "composer.submit") this.send();
          if (action.name === "navigation.open" && typeof action.pageId === "string") {
            this.pluginNavigation.set(action.pageId);
          }
        } else if (message.kind === "log.event") {
          this.pluginLogs.update((logs) => ({
            ...logs,
            [instance]: [...(logs[instance] ?? []), message.body].slice(-100),
          }));
        }
      } catch (error) {
        this.globalError.set(t("store.error.plugin_event_parse", { error: errorMessage(error) }));
      }
    });
    this.syncPlugins();
  }

  setWorkMode(mode: "project" | "bot"): void {
    if (this.workMode() === mode) return;
    this.workMode.set(mode);
    if (mode === "bot") {
      void this.loadTeamChannels();
      const currentMeta = this.current()
        ? this.sessions().find((s) => s.id === this.current())
        : null;
      const botId = currentMeta?.bot_id ?? this.heroBotId() ?? this.bots()[0]?.bot_id ?? null;
      this.desiredBotId = botId;
      this.heroBotId.set(botId);
      this.heroGlobal.set(false);
      this.heroCwd.set(null);
      if (botId) {
        this.applyBotHeroDefaults(botId);
        if (!currentMeta || !currentMeta.bot_id) {
          const main = this.mainSessionForBot(botId);
          if (main) {
            this.botMainSessions.update((map) => ({ ...map, [botId]: main.id }));
            this.openSession(main.id);
          } else {
            this.current.set(null);
          }
        }
      }
    } else {
      this.activeTeamChannelId.set(null);
      this.tasksWorkspaceOpen.set(false);
      this.routinesWorkspaceOpen.set(false);
      this.needsYouOpen.set(false);
      this.desiredBotId = null;
      this.heroBotId.set(null);
      this.heroGlobal.set(false);
      const currentSid = this.current();
      const currentIsBot = Boolean(
        currentSid && (
          this.configurations()[currentSid]?.botId
          || this.sessions().find((s) => s.id === currentSid)?.bot_id
        ),
      );
      if (currentIsBot) {
        const latestProject = this.sessions()
          .filter((s) => !s.bot_id && !s.archived)
          .sort((a, b) => b.updated_at - a.updated_at)[0];
        if (latestProject) this.openSession(latestProject.id);
        else this.current.set(null);
      }
      this.applyHeroDefaults();
    }
  }

  activeBot(): BotProfile | null {
    if (this.workMode() !== "bot") return null;
    const sid = this.current();
    if (sid) {
      const cfgBotId = this.configurations()[sid]?.botId;
      const metaBotId = this.sessions().find((s) => s.id === sid)?.bot_id;
      const resolved = cfgBotId ?? metaBotId ?? null;
      if (resolved) return this.botById(resolved);
    }
    const heroId = this.heroBotId();
    if (heroId) return this.botById(heroId);
    return this.bots()[0] ?? null;
  }

  sessionChannelId(sessionId: string): string | null {
    const mapped = this.sessionChannels()[sessionId];
    if (mapped) return mapped;
    const meta = this.sessions().find((s) => s.id === sessionId);
    return meta?.channel_id ?? null;
  }

  mainSessionForBot(botId: string): SessionMeta | null {
    const active = this.sessions().filter((s) => s.bot_id === botId && !s.archived && !s.channel_id);
    if (active.length === 0) return null;
    const remembered = this.botMainSessions()[botId];
    if (remembered) {
      const found = active.find((s) => s.id === remembered);
      if (found) return found;
    }
    const sorted = [...active].sort((a, b) => a.created_at - b.created_at || a.id.localeCompare(b.id));
    return sorted[0] ?? null;
  }

  botThreads(botId: string): SessionMeta[] {
    const active = this.sessions().filter((s) => s.bot_id === botId && !s.archived && !s.channel_id);
    if (active.length === 0) return [];
    const main = this.mainSessionForBot(botId);
    const others = active
      .filter((s) => s.id !== main?.id)
      .sort((a, b) => b.updated_at - a.updated_at);
    return main ? [main, ...others] : others;
  }

  openBotContact(botId: string): void {
    this.autoOpen = false;
    this.pendingSubmission = null;
    this.optimisticUser.set(null);
    this.clearLoadingSession();
    this.activeTeamChannelId.set(null);
    this.tasksWorkspaceOpen.set(false);
    this.routinesWorkspaceOpen.set(false);
    this.needsYouOpen.set(false);
    this.workMode.set("bot");
    this.desiredBotId = botId;
    this.heroBotId.set(botId);
    const bot = this.botById(botId);
    this.heroCwd.set(null);
    this.heroGlobal.set(false);
    this.heroModelDirty = false;
    this.applyBotHeroDefaults(botId);
    this.globalError.set("");
    this.markBotRoutinesRead(botId);
    const main = this.mainSessionForBot(botId);
    if (main) {
      this.botMainSessions.update((map) => ({ ...map, [botId]: main.id }));
      if (this.current() !== main.id) this.openSession(main.id);
      else this.markSessionRead(main.id);
      return;
    }
    if (this.pendingBotMainSession === botId) return;
    const configuration = this.configuration();
    this.current.set(null);
    this.currentTitle.set(bot?.name ?? t("store.new_task"));
    this.currentModel.set("");
    this.pendingBotMainSession = botId;
    if (this.command({
      NewSession: {
        cwd: "",
        provider_id: configuration.providerId,
        model_id: configuration.modelId,
        reasoning_level: configuration.reasoningLevel,
        permissions: configuration.permissions,
        plan_enabled: configuration.planEnabled,
        bot_id: botId,
        global: false,
      },
    })) {
      this.pendingNewSessions.push({ botId });
    } else {
      this.pendingBotMainSession = null;
    }
  }

  newBotSideThread(botId: string): void {
    this.autoOpen = false;
    this.pendingSubmission = null;
    this.optimisticUser.set(null);
    this.clearLoadingSession();
    this.activeTeamChannelId.set(null);
    this.tasksWorkspaceOpen.set(false);
    this.routinesWorkspaceOpen.set(false);
    this.needsYouOpen.set(false);
    this.workMode.set("bot");
    this.desiredBotId = botId;
    this.heroBotId.set(botId);
    this.heroCwd.set(null);
    this.heroGlobal.set(false);
    this.heroModelDirty = false;
    this.applyBotHeroDefaults(botId);
    this.globalError.set("");
    const configuration = this.configuration();
    this.current.set(null);
    this.currentTitle.set(t("bot.side_thread.new_title"));
    this.currentModel.set("");
    if (this.command({
      NewSession: {
        cwd: "",
        provider_id: configuration.providerId,
        model_id: configuration.modelId,
        reasoning_level: configuration.reasoningLevel,
        permissions: configuration.permissions,
        plan_enabled: configuration.planEnabled,
        bot_id: botId,
        global: false,
      },
    })) {
      this.pendingNewSessions.push({ botId });
    }
  }

  closeBotSideThread(botId: string, sessionId: string): void {
    const main = this.mainSessionForBot(botId);
    if (main?.id === sessionId) return;
    this.setSessionArchived(sessionId, true);
    if (this.current() === sessionId && main) {
      this.openSession(main.id);
    }
  }

  openBotInspector(
    botId: string,
    tab?: "profile" | "capabilities" | "memory" | "routines",
    memoryFile?: string,
  ): void {
    this.markBotRoutinesRead(botId);
    void this.inspectBotMemory(botId);
    void this.loadBotParticipations(botId);
    if (tab) {
      this.botInspectorTab.set(tab);
    }
    if (memoryFile) {
      this.memoryTargetFile.set({ owner: `bot:${botId}`, file: memoryFile, nonce: Date.now() + Math.random() });
    }
    this.rightPanelRequest.set({
      kind: "bot",
      key: `bot-${botId}-${Date.now()}`,
      botId,
    });
  }

  openTeamPanel(
    channelId: string,
    tab?: "board" | "activity" | "routines" | "memory",
    memoryFile?: string,
  ): void {
    if (tab) {
      this.teamPanelTab.set(tab);
    }
    if (tab === "memory") {
      void this.inspectTeamMemory(channelId);
    } else if (tab === "activity") {
      void this.loadTeamAssignments(channelId);
    } else if (tab === "routines") {
      void this.loadRoutines({ teamChannelId: channelId });
    }
    if (memoryFile) {
      this.memoryTargetFile.set({ owner: `team:${channelId}`, file: memoryFile, nonce: Date.now() + Math.random() });
    }
    this.rightPanelRequest.set({
      kind: "team",
      key: `team-${channelId}-${Date.now()}`,
      channelId,
    });
  }

  insertTeamMention(channelId: string, botId: string, label: string): void {
    this.pendingTeamMention.set({
      channelId,
      botId,
      label,
      nonce: Date.now() + Math.random(),
    });
  }

  async inspectBotMemory(botId: string): Promise<BotMemoryInspection | null> {
    try {
      const result = await this.agent.inspectBotMemory(botId) as BotMemoryInspection;
      if (result && typeof result.bot_id === "string") {
        this.botMemories.update((all) => ({ ...all, [botId]: result }));
        return result;
      }
      return null;
    } catch {
      return null;
    }
  }

  async saveBotMemory(botId: string, path: string, content: string): Promise<BotMemorySaveResult> {
    const result = await this.agent.saveBotMemory(botId, path, content) as BotMemorySaveResult;
    await this.inspectBotMemory(botId);
    return result;
  }

  async deleteBotMemory(botId: string, path: string): Promise<boolean> {
    const deleted = await this.agent.deleteBotMemory(botId, path);
    await this.inspectBotMemory(botId);
    return deleted;
  }

  async loadBotSkills(botId: string): Promise<BotSkillInfo[]> {
    try {
      const list = (await this.agent.listBotSkills(botId)) as BotSkillInfo[];
      const normalized = Array.isArray(list) ? list : [];
      this.botSkills.update((all) => ({ ...all, [botId]: normalized }));
      return normalized;
    } catch {
      return this.botSkills()[botId] ?? [];
    }
  }

  async saveBotSkill(
    botId: string,
    dirName: string,
    markdown: string,
    create: boolean,
  ): Promise<BotSkillInfo> {
    const saved = (await this.agent.saveBotSkill(botId, dirName, markdown, create)) as BotSkillInfo;
    await this.loadBotSkills(botId);
    return saved;
  }

  async deleteBotSkill(botId: string, dirName: string): Promise<boolean> {
    const deleted = await this.agent.deleteBotSkill(botId, dirName);
    await this.loadBotSkills(botId);
    return deleted;
  }

  async setBotSkillEnabled(botId: string, path: string, enabled: boolean): Promise<boolean> {
    const ok = await this.agent.setBotSkillEnabled(botId, path, enabled);
    await this.loadBotSkills(botId);
    return ok;
  }

  async loadBotParticipations(botId: string, limit = 20): Promise<BotParticipation[]> {
    try {
      const result = await this.agent.listBotParticipations(botId, limit);
      const list = Array.isArray(result?.participations) ? result.participations : [];
      this.botParticipations.update((all) => ({ ...all, [botId]: list }));
      return list;
    } catch {
      return [];
    }
  }

  async invokeProjectExpert(
    sessionId: string,
    botId: string,
    prompt: string,
    files: string[] = [],
    fallbackDraft?: string,
    fallbackFiles?: string[],
  ): Promise<void> {
    try {
      await this.agent.invokeProjectExpert(sessionId, botId, prompt, files);
      void this.loadBotParticipations(botId);
    } catch (error) {
      this.globalError.set(error instanceof Error ? error.message : String(error));
      if (this.current() === sessionId && !this.draft().trim()) {
        this.draft.set(fallbackDraft ?? prompt);
        this.draftExpertBotId.set(botId);
        if (fallbackFiles && fallbackFiles.length > 0 && this.draftFiles().length === 0) {
          this.draftFiles.set(fallbackFiles);
        }
      }
    }
  }

  async cancelProjectExpert(sessionId?: string | null): Promise<boolean> {
    const sid = sessionId ?? this.current();
    if (!sid) return false;
    const active = this.expertStreams()[sid];
    if (!active?.running || !active.expert_session_id) return false;
    try {
      return await this.agent.cancelProjectExpert(active.expert_session_id);
    } catch {
      return false;
    }
  }

  async takeOverDispatch(sessionId?: string | null): Promise<boolean> {
    const sid = sessionId ?? this.current();
    if (!sid) return false;
    try {
      return await this.agent.takeOverDispatch(sid);
    } catch (error) {
      this.globalError.set(errorMessage(error));
      return false;
    }
  }

  openDispatchedSession(sessionId: string, openChanges = false): void {
    this.openSession(sessionId);
    if (openChanges) {
      this.openChanges();
    }
  }

  async inspectTeamMemory(channelId: string): Promise<BotMemoryInspection | null> {
    try {
      const result = await this.agent.inspectTeamMemory(channelId) as BotMemoryInspection;
      if (result && Array.isArray(result.files)) {
        this.teamMemories.update((all) => ({ ...all, [channelId]: result }));
        return result;
      }
      return null;
    } catch {
      return null;
    }
  }

  async saveTeamMemory(channelId: string, path: string, content: string): Promise<BotMemorySaveResult> {
    const result = await this.agent.saveTeamMemory(channelId, path, content) as BotMemorySaveResult;
    await this.inspectTeamMemory(channelId);
    return result;
  }

  async deleteTeamMemory(channelId: string, path: string): Promise<boolean> {
    const deleted = await this.agent.deleteTeamMemory(channelId, path);
    await this.inspectTeamMemory(channelId);
    return deleted;
  }

  daemonHttpOrigin(): string | null {
    return this.agent.daemonHttpOrigin;
  }

  enabledRoutineCount(): number {
    return this.allRoutines().filter((r) => r.enabled).length;
  }

  totalUnreadRoutineCount(): number {
    return Object.values(this.unreadRoutines()).reduce((sum, item) => sum + item.count, 0);
  }

  async loadAllRoutines(): Promise<Routine[]> {
    try {
      const list = await this.agent.listRoutines({}) as Routine[];
      this.allRoutines.set(list);
      return list;
    } catch {
      return this.allRoutines();
    }
  }

  async loadRecentRoutineRuns(limit = 50): Promise<RoutineRun[]> {
    try {
      const list = await this.agent.listRecentRoutineRuns(limit) as RoutineRun[];
      this.recentRoutineRuns.set(list);
      return list;
    } catch {
      return this.recentRoutineRuns();
    }
  }

  private async refreshAllRoutineCaches(): Promise<void> {
    const all = await this.loadAllRoutines();
    this.routines.update((prev) => {
      const next: Record<string, Routine[]> = {};
      for (const key of Object.keys(prev)) {
        if (key.startsWith("team:")) {
          const cid = key.slice("team:".length);
          next[key] = all.filter((r) => r.team_channel_id === cid);
        } else if (key.startsWith("bot:")) {
          const bid = key.slice("bot:".length);
          next[key] = all.filter((r) => r.bot_id === bid);
        } else if (key.startsWith("project:")) {
          const cwd = key.slice("project:".length);
          next[key] = all.filter((r) => !r.bot_id && !r.team_channel_id && r.cwd === cwd);
        } else {
          next[key] = all;
        }
      }
      return next;
    });
    if (this.routinesWorkspaceOpen()) {
      void this.loadRecentRoutineRuns();
    }
  }

  async openRoutinesWorkspace(): Promise<void> {
    this.autoOpen = false;
    this.activeTeamChannelId.set(null);
    this.activeTeamThreadId.set(null);
    this.tasksWorkspaceOpen.set(false);
    this.needsYouOpen.set(false);
    this.routinesWorkspaceOpen.set(true);
    await Promise.all([this.loadAllRoutines(), this.loadRecentRoutineRuns()]);
  }

  openNeedsYou(): void {
    this.autoOpen = false;
    this.activeTeamChannelId.set(null);
    this.activeTeamThreadId.set(null);
    this.tasksWorkspaceOpen.set(false);
    this.routinesWorkspaceOpen.set(false);
    this.needsYouOpen.set(true);
    void this.loadAllTasks();
    void this.loadAllRoutines();
  }

  needsYouItems(): NeedsYouItem[] {
    const out: NeedsYouItem[] = [];
    const sessionsById = new Map(this.sessions().map((s) => [s.id, s]));

    for (const [sessionId, list] of Object.entries(this.approvals())) {
      if (!list || list.length === 0) continue;
      const meta = sessionsById.get(sessionId);
      const botId = meta?.bot_id ?? this.configurations()[sessionId]?.botId ?? null;
      const botName = botId ? (this.botById(botId)?.name ?? botId) : null;
      const channelId = this.sessionChannelId(sessionId);
      const sessionTitle = meta?.title?.trim() || botName || t("notifications.default_session_name");
      for (const approval of list) {
        out.push({
          kind: "approval",
          id: `approval:${sessionId}:${approval.requestId}`,
          sessionId,
          sessionTitle,
          cwd: meta?.cwd || null,
          botId,
          botName,
          channelId,
          approval,
          dispatchProvenance: approval.dispatchProvenance ?? this.dispatchStates()[sessionId]?.provenance ?? null,
          urgent: true,
        });
      }
    }

    for (const [sessionId, question] of Object.entries(this.questions())) {
      if (!question || question.awaitingDispatcher) continue;
      const meta = sessionsById.get(sessionId);
      const botId = meta?.bot_id ?? this.configurations()[sessionId]?.botId ?? null;
      const botName = botId ? (this.botById(botId)?.name ?? botId) : null;
      const channelId = this.sessionChannelId(sessionId);
      const sessionTitle = meta?.title?.trim() || botName || t("notifications.default_session_name");
      out.push({
        kind: "question",
        id: `question:${sessionId}:${question.requestId}`,
        sessionId,
        sessionTitle,
        cwd: meta?.cwd || null,
        botId,
        botName,
        channelId,
        question,
        dispatchProvenance: question.dispatchProvenance ?? this.dispatchStates()[sessionId]?.provenance ?? null,
        urgent: true,
      });
    }

    const channelsById = new Map(this.teamChannels().map((ch) => [ch.channel_id, ch]));
    const reviewTasks = this.allTasks()
      .filter((task) => task.status === "in_review" || task.status === "blocked")
      .sort((a, b) => Number(b.status === "blocked") - Number(a.status === "blocked") || b.updated_at_ms - a.updated_at_ms);
    for (const task of reviewTasks) {
      out.push({
        kind: "task",
        id: `task:${task.task_id}`,
        task,
        channelName: task.channel_id ? (channelsById.get(task.channel_id)?.name ?? task.channel_id) : null,
        urgent: task.status === "blocked",
      });
    }

    const routineAlerts = Object.values(this.unreadRoutines()).sort((a, b) => b.updatedAtMs - a.updatedAtMs);
    for (const alert of routineAlerts) {
      out.push({
        kind: "routine",
        id: `routine:${alert.routineId}`,
        alert,
        urgent: alert.status === "failed" || alert.status === "timed_out",
      });
    }

    return out;
  }

  needsYouCount(): number {
    return this.needsYouItems().length;
  }

  openNeedsYouRoutine(alert: UnreadRoutineAlert): void {
    this.needsYouOpen.set(false);
    this.openNotificationTarget("", {
      kind: "routine",
      routineId: alert.routineId,
      botId: alert.botId,
      cwd: alert.cwd,
      sessionId: alert.sessionId,
      channel: alert.channel,
    });
  }

  taskBySessionId(sessionId: string): Task | null {
    return this.allTasks().find((task) => task.active_session_id === sessionId) ?? null;
  }

  workspaceActiveTasks(workspacePath: string): Task[] {
    const target = normalizeWorkspacePathKey(workspacePath, null);
    if (!target) return [];
    return this.allTasks()
      .filter((task) =>
        (task.status === "in_progress" || task.status === "in_review" || task.status === "blocked")
        && Boolean(task.workspace_cwd?.trim())
        && normalizeWorkspacePathKey(task.workspace_cwd!, null) === target
      )
      .sort((a, b) => b.updated_at_ms - a.updated_at_ms);
  }

  private routineScopeKey(params: {
    botId?: string | null;
    cwd?: string | null;
    teamChannelId?: string | null;
    projectOnly?: boolean;
  }): string {
    if (params.teamChannelId) return `team:${params.teamChannelId}`;
    if (params.botId) return `bot:${params.botId}`;
    return `project:${params.cwd ?? this.cwd()}`;
  }

  routinesForScope(params: {
    botId?: string | null;
    cwd?: string | null;
    teamChannelId?: string | null;
    projectOnly?: boolean;
  }): Routine[] {
    return this.routines()[this.routineScopeKey(params)] ?? [];
  }

  async loadRoutines(params: {
    botId?: string | null;
    cwd?: string | null;
    teamChannelId?: string | null;
    projectOnly?: boolean;
  }): Promise<Routine[]> {
    const key = this.routineScopeKey(params);
    const list = await this.agent.listRoutines({
      bot_id: params.teamChannelId ? null : (params.botId ?? null),
      cwd: params.teamChannelId || params.botId ? null : (params.cwd ?? this.cwd()),
      team_channel_id: params.teamChannelId ?? null,
      project_only: Boolean(params.projectOnly),
    }) as Routine[];
    this.routines.update((all) => ({ ...all, [key]: list }));
    return list;
  }

  async upsertRoutine(
    routine: Routine,
    scope?: { botId?: string | null; cwd?: string | null; teamChannelId?: string | null; projectOnly?: boolean },
  ): Promise<Routine> {
    const saved = await this.agent.upsertRoutine(routine as unknown as Record<string, unknown>) as Routine;
    if (scope) {
      await this.loadRoutines(scope);
      if (saved.team_channel_id && scope.teamChannelId !== saved.team_channel_id) {
        void this.loadRoutines({ teamChannelId: saved.team_channel_id });
      }
    }
    await this.loadAllRoutines();
    return saved;
  }

  async toggleRoutine(
    routineId: string,
    enabled: boolean,
    scope?: { botId?: string | null; cwd?: string | null; teamChannelId?: string | null; projectOnly?: boolean },
  ): Promise<Routine> {
    const saved = await this.agent.toggleRoutine(routineId, enabled) as Routine;
    if (scope) await this.loadRoutines(scope);
    await this.loadAllRoutines();
    return saved;
  }

  async deleteRoutine(
    routineId: string,
    scope?: { botId?: string | null; cwd?: string | null; teamChannelId?: string | null; projectOnly?: boolean },
  ): Promise<boolean> {
    const deleted = await this.agent.deleteRoutine(routineId);
    if (scope) await this.loadRoutines(scope);
    await this.loadAllRoutines();
    return deleted;
  }

  async loadRoutineRuns(routineId: string, limit = 20): Promise<RoutineRun[]> {
    const list = await this.agent.listRoutineRuns(routineId, limit) as RoutineRun[];
    this.routineRuns.update((all) => ({ ...all, [routineId]: list }));
    return list;
  }

  async runRoutineNow(
    routineId: string,
    scope?: { botId?: string | null; cwd?: string | null; teamChannelId?: string | null; projectOnly?: boolean },
  ): Promise<RoutineRun> {
    this.routineRunning.update((all) => ({ ...all, [routineId]: true }));
    try {
      const run = await this.agent.runRoutineNow(routineId) as RoutineRun;
      const tasks: Array<Promise<unknown>> = [
        this.loadRoutineRuns(routineId),
        this.loadAllRoutines(),
        this.loadRecentRoutineRuns(),
      ];
      if (scope) tasks.push(this.loadRoutines(scope));
      await Promise.all(tasks);
      return run;
    } finally {
      this.routineRunning.update((all) => ({ ...all, [routineId]: false }));
    }
  }

  openProjectRoutines(cwd?: string): void {
    const target = cwd ?? this.cwd();
    this.markProjectRoutinesRead(target);
    void this.loadRoutines({ cwd: target, projectOnly: true });
    this.rightPanelRequest.set({
      kind: "routines",
      key: `routines-${target}-${Date.now()}`,
      cwd: target,
    });
  }

  openExtensionTab(tabId: string): void {
    const trimmed = tabId.trim();
    if (!trimmed) return;
    this.rightPanelRequest.set({
      kind: "extension",
      key: `extension-${trimmed}-${Date.now()}`,
      tabId: trimmed,
    });
  }

  setAppForeground(foreground: boolean): void {
    this.appForeground.set(foreground);
    if (foreground && this.activeTeamChannelId() === null) {
      const current = this.current();
      if (current) this.markSessionRead(current);
    }
  }

  applyDispatchState(state: DispatchSessionState): void {
    const sid = state.session_id;
    this.dispatchStates.update((all) => {
      if (!state.provenance) {
        if (!(sid in all)) return all;
        const next = { ...all };
        delete next[sid];
        return next;
      }
      return { ...all, [sid]: state };
    });

    const existingApprovals = this.approvals()[sid];
    if (existingApprovals && existingApprovals.length > 0) {
      this.approvals.update((all) => ({
        ...all,
        [sid]: (all[sid] ?? []).map((item) => ({
          ...item,
          dispatchProvenance: state.provenance ?? item.dispatchProvenance ?? null,
        })),
      }));
    }

    const existingQuestion = this.questions()[sid];
    if (existingQuestion) {
      const wasAwaiting = Boolean(existingQuestion.awaitingDispatcher);
      const nowAwaiting = state.awaiting_dispatcher_question_ids.includes(existingQuestion.requestId);
      const escalatedReason =
        state.escalated_question_id === existingQuestion.requestId
          ? state.escalated_reason ?? existingQuestion.escalatedReason ?? null
          : existingQuestion.escalatedReason ?? null;
      const nextProvenance = state.provenance ?? existingQuestion.dispatchProvenance ?? null;
      if (
        wasAwaiting !== nowAwaiting
        || escalatedReason !== (existingQuestion.escalatedReason ?? null)
        || nextProvenance !== (existingQuestion.dispatchProvenance ?? null)
      ) {
        this.questions.update((all) => ({
          ...all,
          [sid]: all[sid]
            ? {
                ...all[sid]!,
                dispatchProvenance: nextProvenance,
                awaitingDispatcher: nowAwaiting,
                escalatedReason,
              }
            : null,
        }));
      }
      if (
        wasAwaiting
        && !nowAwaiting
        && !this.appForeground()
        && !this.notifiedRequests.has(existingQuestion.requestId)
      ) {
        this.notifiedRequests.add(existingQuestion.requestId);
        const name = this.sessionDisplayName(sid);
        const firstQuestion = existingQuestion.questions[0]?.question
          ? String(existingQuestion.questions[0].question)
          : "";
        this.notifications.notify(
          { kind: "session", sessionId: sid },
          {
            title: t("notifications.question.title", { name }),
            body: compactNotificationBody(firstQuestion),
            critical: true,
          },
        );
      }
    }
  }

  sessionPendingAttention(sessionId: string): number {
    const approvals = this.approvals()[sessionId]?.length ?? 0;
    const q = this.questions()[sessionId];
    const question = q && !q.awaitingDispatcher ? 1 : 0;
    return approvals + question;
  }

  sessionUnreadCount(sessionId: string): number {
    return this.unreadSessions()[sessionId] ?? 0;
  }

  private extraRoutineUnreadCount(predicate: (alert: UnreadRoutineAlert) => boolean): number {
    const unreadSessions = this.unreadSessions();
    let total = 0;
    for (const alert of Object.values(this.unreadRoutines())) {
      if (!predicate(alert)) continue;
      if (alert.channel === "in_chat" && alert.sessionId && (unreadSessions[alert.sessionId] ?? 0) > 0) {
        continue;
      }
      total += alert.count;
    }
    return total;
  }

  botPendingAttention(botId: string): number {
    let total = 0;
    for (const session of this.botThreads(botId)) {
      total += this.sessionPendingAttention(session.id);
    }
    return total;
  }

  botUnreadCount(botId: string): number {
    let total = 0;
    for (const session of this.botThreads(botId)) {
      total += this.sessionUnreadCount(session.id);
    }
    total += this.extraRoutineUnreadCount((alert) => alert.botId === botId);
    return total;
  }

  displayWorkspacePath(cwd: string, remoteDeviceId: string | null = null): string {
    if (!cwd || remoteDeviceId) return cwd;
    const target = normalizeWorkspacePathKey(cwd, null);
    if (!target) return cwd;
    const isUnder = (candidate: string, root: string) =>
      candidate === root || candidate.startsWith(`${root}\\`) || candidate.startsWith(`${root}/`);
    for (const session of this.sessions()) {
      if (!session.worktree_repo_root || session.remote_device_id) continue;
      const sessionKey = normalizeWorkspacePathKey(session.cwd, null);
      if (sessionKey && isUnder(target, sessionKey)) {
        return session.worktree_repo_root;
      }
    }
    for (const entry of this.worktrees()) {
      const wtKey = normalizeWorkspacePathKey(entry.worktree.worktree_path, null);
      if (wtKey && isUnder(target, wtKey)) {
        return entry.worktree.repo_root;
      }
    }
    for (const entry of Object.values(this.taskWorktrees())) {
      if (!entry) continue;
      const wtKey = normalizeWorkspacePathKey(entry.worktree.worktree_path, null);
      if (wtKey && isUnder(target, wtKey)) {
        return entry.worktree.repo_root;
      }
    }
    return cwd;
  }

  /**
   * Returns the user-chosen active project workspace path (from the active project
   * session or explicit hero selection), or empty string when none has been chosen yet.
   * Deliberately avoids falling back to the daemon's startup directory.
   */
  activeWorkspacePath(): string {
    const sid = this.current();
    if (sid) {
      const session = this.sessions().find((s) => s.id === sid);
      if (session && !session.global && !session.bot_id && session.cwd && session.cwd !== ".") {
        return sessionWorkspacePath(session);
      }
    }
    const hero = this.heroCwd();
    if (hero && hero !== ".") {
      return this.displayWorkspacePath(hero, this.heroRemoteDeviceId());
    }
    return "";
  }

  workspacePendingAttention(cwd: string, remoteDeviceId: string | null = null): number {
    const targetKey = workspaceIdentityKey(cwd, remoteDeviceId);
    if (!targetKey) return 0;
    let total = 0;
    for (const session of this.sessions()) {
      if (session.bot_id || session.global) continue;
      if (workspaceIdentityKey(sessionWorkspacePath(session), session.remote_device_id ?? null) === targetKey) {
        total += this.sessionPendingAttention(session.id);
      }
    }
    return total;
  }

  workspaceUnreadCount(cwd: string, remoteDeviceId: string | null = null): number {
    const targetKey = workspaceIdentityKey(cwd, remoteDeviceId);
    if (!targetKey) return 0;
    let total = 0;
    for (const session of this.sessions()) {
      if (session.bot_id || session.global) continue;
      if (workspaceIdentityKey(sessionWorkspacePath(session), session.remote_device_id ?? null) === targetKey) {
        total += this.sessionUnreadCount(session.id);
      }
    }
    if (!remoteDeviceId) {
      total += this.extraRoutineUnreadCount(
        (alert) => !alert.botId && Boolean(alert.cwd) && workspaceIdentityKey(alert.cwd!, null) === targetKey,
      );
    }
    return total;
  }

  channelPendingApprovals(channelId: string): Array<{ sessionId: string; botId: string | null; approval: PendingApproval }> {
    const result: Array<{ sessionId: string; botId: string | null; approval: PendingApproval }> = [];
    const allApprovals = this.approvals();
    const configs = this.configurations();
    for (const [sessionId, list] of Object.entries(allApprovals)) {
      if (!list || list.length === 0) continue;
      if (this.sessionChannelId(sessionId) !== channelId) continue;
      const botId = configs[sessionId]?.botId
        ?? this.sessions().find((s) => s.id === sessionId)?.bot_id
        ?? null;
      for (const approval of list) {
        result.push({ sessionId, botId, approval });
      }
    }
    return result;
  }

  channelPendingQuestions(channelId: string): Array<{ sessionId: string; botId: string | null; question: PendingQuestion }> {
    const result: Array<{ sessionId: string; botId: string | null; question: PendingQuestion }> = [];
    const allQuestions = this.questions();
    const configs = this.configurations();
    for (const [sessionId, question] of Object.entries(allQuestions)) {
      if (!question) continue;
      if (this.sessionChannelId(sessionId) !== channelId) continue;
      const botId = configs[sessionId]?.botId
        ?? this.sessions().find((s) => s.id === sessionId)?.bot_id
        ?? null;
      result.push({ sessionId, botId, question });
    }
    return result;
  }

  channelPendingAttention(channelId: string): number {
    return this.channelPendingApprovals(channelId).length + this.channelPendingQuestions(channelId).length;
  }

  channelUnreadCount(channelId: string): number {
    return this.teamUnread()[channelId] ?? 0;
  }

  modeAttention(mode: "project" | "bot"): { pending: number; unread: number } {
    const isBot = mode === "bot";
    let pending = 0;
    let unread = 0;
    const knownSessions = new Set<string>();
    for (const session of this.sessions()) {
      knownSessions.add(session.id);
      if (session.channel_id) {
        if (!isBot && session.channel_id.startsWith("__expert__:")) {
          pending += this.sessionPendingAttention(session.id);
        }
        continue;
      }
      if (Boolean(session.bot_id) !== isBot) continue;
      pending += this.sessionPendingAttention(session.id);
      unread += this.sessionUnreadCount(session.id);
    }
    if (isBot) {
      for (const ch of this.teamChannels()) {
        pending += this.channelPendingAttention(ch.channel_id);
        unread += this.channelUnreadCount(ch.channel_id);
      }
    } else {
      // Include active/unlisted session ids (e.g. brand-new turns before session list refresh).
      const unlisted = new Set<string>([
        ...Object.keys(this.approvals()),
        ...Object.keys(this.questions()),
        ...Object.keys(this.unreadSessions()),
      ]);
      for (const sessionId of unlisted) {
        if (knownSessions.has(sessionId)) continue;
        const chId = this.sessionChannelId(sessionId);
        if (chId && !chId.startsWith("__expert__:")) continue;
        pending += this.sessionPendingAttention(sessionId);
        unread += this.sessionUnreadCount(sessionId);
      }
    }
    unread += this.extraRoutineUnreadCount((alert) => Boolean(alert.botId) === isBot);
    return { pending, unread };
  }

  totalBadgeCount(): number {
    const project = this.modeAttention("project");
    const bot = this.modeAttention("bot");
    return project.pending + project.unread + bot.pending + bot.unread;
  }

  markSessionRead(sessionId: string): void {
    if (this.unreadSessions()[sessionId]) {
      this.unreadSessions.update((all) => {
        if (!all[sessionId]) return all;
        const next = { ...all };
        delete next[sessionId];
        return next;
      });
    }
    const matchingRoutines = Object.values(this.unreadRoutines()).filter(
      (alert) => alert.sessionId === sessionId,
    );
    if (matchingRoutines.length > 0) {
      this.unreadRoutines.update((all) => {
        const next = { ...all };
        for (const alert of matchingRoutines) delete next[alert.routineId];
        return next;
      });
      for (const alert of matchingRoutines) {
        this.notifications.close(`routine:${alert.routineId}`);
      }
    }
    if (this.sessionPendingAttention(sessionId) === 0) {
      this.notifications.close(notificationIdForTarget({ kind: "session", sessionId }));
    }
  }

  markRoutineRead(routineId: string): void {
    if (this.unreadRoutines()[routineId]) {
      this.unreadRoutines.update((all) => {
        if (!all[routineId]) return all;
        const next = { ...all };
        delete next[routineId];
        return next;
      });
    }
    this.notifications.close(`routine:${routineId}`);
  }

  markBotRoutinesRead(botId: string): void {
    const matching = Object.values(this.unreadRoutines()).filter((alert) => alert.botId === botId);
    if (matching.length === 0) return;
    this.unreadRoutines.update((all) => {
      const next = { ...all };
      for (const alert of matching) delete next[alert.routineId];
      return next;
    });
    for (const alert of matching) {
      this.notifications.close(`routine:${alert.routineId}`);
    }
  }

  markProjectRoutinesRead(cwd: string): void {
    const targetKey = workspaceIdentityKey(cwd, null);
    if (!targetKey) return;
    const matching = Object.values(this.unreadRoutines()).filter(
      (alert) => !alert.botId && Boolean(alert.cwd) && workspaceIdentityKey(alert.cwd!, null) === targetKey,
    );
    if (matching.length === 0) return;
    this.unreadRoutines.update((all) => {
      const next = { ...all };
      for (const alert of matching) delete next[alert.routineId];
      return next;
    });
    for (const alert of matching) {
      this.notifications.close(`routine:${alert.routineId}`);
    }
  }

  handleRoutineRunFinished(routine: Routine, run: RoutineRun): void {
    batch(() => {
      this.routineRunning.update((all) => ({ ...all, [routine.routine_id]: false }));
      const scopeKeys = new Set<string>();
      if (routine.team_channel_id) scopeKeys.add(`team:${routine.team_channel_id}`);
      if (routine.bot_id) scopeKeys.add(`bot:${routine.bot_id}`);
      else if (routine.cwd && !routine.team_channel_id) scopeKeys.add(`project:${routine.cwd}`);
      this.routines.update((all) => {
        let changed = false;
        const next = { ...all };
        for (const [key, list] of Object.entries(all)) {
          const index = list.findIndex((item) => item.routine_id === routine.routine_id);
          if (index >= 0) {
            const updated = [...list];
            updated[index] = routine;
            next[key] = updated;
            changed = true;
          } else if (scopeKeys.has(key)) {
            next[key] = [routine, ...list];
            changed = true;
          }
        }
        return changed ? next : all;
      });
      this.routineRuns.update((all) => {
        const existing = all[routine.routine_id] ?? [];
        const deduped = [run, ...existing.filter((item) => item.run_id !== run.run_id)].slice(0, 30);
        return { ...all, [routine.routine_id]: deduped };
      });
      this.allRoutines.update((list) => {
        const idx = list.findIndex((item) => item.routine_id === routine.routine_id);
        if (idx >= 0) {
          const updated = [...list];
          updated[idx] = routine;
          return updated;
        }
        return [routine, ...list];
      });
      this.recentRoutineRuns.update((list) =>
        [run, ...list.filter((item) => item.run_id !== run.run_id)].slice(0, 50),
      );

      if (run.status === "quiet" || run.status === "skipped_precheck" || run.quiet) return;

      const viewingTeamChannel = Boolean(routine.team_channel_id)
        && this.appForeground()
        && this.activeTeamChannelId() === routine.team_channel_id;
      const viewingInChat = viewingTeamChannel || (routine.channel === "in_chat"
        && Boolean(run.session_id)
        && this.isActivelyViewingSession(run.session_id!));
      if (!viewingInChat) {
        this.unreadRoutines.update((all) => {
          const prev = all[routine.routine_id];
          return {
            ...all,
            [routine.routine_id]: {
              routineId: routine.routine_id,
              routineName: routine.name,
              botId: routine.bot_id ?? null,
              cwd: routine.cwd ?? null,
              sessionId: run.session_id ?? null,
              channel: routine.channel,
              status: run.status,
              count: (prev?.count ?? 0) + 1,
              updatedAtMs: run.ended_at_ms ?? Date.now(),
            },
          };
        });
      }

      if (!this.appForeground()) {
        const titleKey = run.status === "succeeded"
          ? "notifications.routine.succeeded_title"
          : run.status === "timed_out"
            ? "notifications.routine.timed_out_title"
            : run.status === "cancelled"
              ? "notifications.routine.cancelled_title"
              : "notifications.routine.failed_title";
        const body = compactNotificationBody(run.error || run.summary)
          || t("notifications.routine.default_body");
        this.notifications.notify(
          {
            kind: "routine",
            routineId: routine.routine_id,
            botId: routine.bot_id ?? null,
            cwd: routine.cwd ?? null,
            sessionId: run.session_id ?? null,
            channel: routine.channel,
          },
          {
            title: t(titleKey, { name: routine.name }),
            body,
            critical: run.status === "failed" || run.status === "timed_out",
          },
        );
      }
    });
  }

  openNotificationTarget(id: string, target: NotificationTarget | null): void {
    this.notifications.close(id);
    if (!target) return;
    if (target.kind === "session") {
      const meta = this.sessions().find((s) => s.id === target.sessionId);
      if (meta?.bot_id) {
        this.workMode.set("bot");
        this.heroBotId.set(meta.bot_id);
      } else if (meta) {
        this.workMode.set("project");
      }
      this.openSession(target.sessionId);
      return;
    }
    this.markRoutineRead(target.routineId);
    if (target.channel === "in_chat" && target.sessionId) {
      if (target.botId) {
        this.workMode.set("bot");
        this.heroBotId.set(target.botId);
      } else {
        this.workMode.set("project");
      }
      this.openSession(target.sessionId);
      return;
    }
    if (target.botId) {
      this.openBotContact(target.botId);
      this.openBotInspector(target.botId);
      return;
    }
    if (target.cwd) {
      this.workMode.set("project");
      this.openProjectRoutines(target.cwd);
      return;
    }
    for (const list of Object.values(this.routines())) {
      const found = list.find((item) => item.routine_id === target.routineId);
      if (found) {
        if (found.bot_id) {
          this.openBotContact(found.bot_id);
          this.openBotInspector(found.bot_id);
        } else if (found.cwd) {
          this.workMode.set("project");
          this.openProjectRoutines(found.cwd);
        }
        return;
      }
    }
  }

  private sessionDisplayName(sessionId: string): string {
    const meta = this.sessions().find((session) => session.id === sessionId);
    if (meta?.bot_id) {
      const bot = this.botById(meta.bot_id);
      if (bot?.name) return bot.name;
    }
    if (meta?.title?.trim()) return meta.title.trim();
    return t("notifications.default_session_name");
  }

  private latestAssistantPreview(sessionId: string): string {
    const items = this.items()[sessionId] ?? [];
    for (let index = items.length - 1; index >= 0; index -= 1) {
      const item = items[index];
      if (item.kind === "markdown" && item.text.trim()) {
        return compactNotificationBody(item.text);
      }
    }
    return "";
  }

  private isActivelyViewingSession(sessionId: string): boolean {
    return this.appForeground()
      && this.current() === sessionId
      && this.activeTeamChannelId() === null;
  }

  private markSessionUnread(sessionId: string): void {
    this.unreadSessions.update((all) => ({
      ...all,
      [sessionId]: (all[sessionId] ?? 0) + 1,
    }));
  }

  activeTeamChannel(): TeamChannel | null {
    if (this.workMode() !== "bot") return null;
    const id = this.activeTeamChannelId();
    if (!id) return null;
    return this.teamChannels().find((ch) => ch.channel_id === id) ?? null;
  }

  teamRoomKey(channelId: string, threadId?: string | null): string {
    return threadId ? `${channelId}::${threadId}` : channelId;
  }

  isTeamChannelRunning(channelId: string): boolean {
    const streams = this.teamStreams();
    if (streams[channelId]?.running) return true;
    const prefix = `${channelId}::`;
    return Object.entries(streams).some(([key, val]) => key.startsWith(prefix) && val.running);
  }

  async loadTeamChannels(): Promise<TeamChannel[]> {
    try {
      const list = await this.agent.listTeamChannels() as TeamChannel[];
      this.teamChannels.set(list);
      const threadEntries = await Promise.all(
        list.map(async (ch) => {
          try {
            const threads = await this.agent.listTeamThreads(ch.channel_id) as TeamThread[];
            return [ch.channel_id, threads] as const;
          } catch {
            return [ch.channel_id, this.teamThreads()[ch.channel_id] ?? []] as const;
          }
        }),
      );
      this.teamThreads.set(Object.fromEntries(threadEntries));
      void this.loadAllTasks();
      void this.loadAllRoutines();
      return list;
    } catch {
      return this.teamChannels();
    }
  }

  allTasks(): Task[] {
    const map = this.tasks();
    const list: Task[] = [];
    for (const tasks of Object.values(map)) {
      list.push(...tasks);
    }
    return list.sort((a, b) => b.updated_at_ms - a.updated_at_ms || (b.number ?? 0) - (a.number ?? 0));
  }

  openTaskCount(): number {
    return this.allTasks().filter(
      (task) => task.status !== "done" && task.status !== "cancelled",
    ).length;
  }

  async loadAllTasks(): Promise<Task[]> {
    try {
      const list = await this.agent.listAllTasks() as Task[];
      const grouped: Record<string, Task[]> = {};
      for (const ch of this.teamChannels()) {
        grouped[ch.channel_id] = [];
      }
      for (const task of list) {
        if (!grouped[task.channel_id]) grouped[task.channel_id] = [];
        grouped[task.channel_id]!.push(task);
      }
      this.tasks.set(grouped);
      return list;
    } catch {
      return this.allTasks();
    }
  }

  async openTasksWorkspace(
    channelFilter = "all",
    taskId: string | null = null,
    cwdFilter = "all",
  ): Promise<void> {
    this.autoOpen = false;
    this.activeTeamChannelId.set(null);
    this.activeTeamThreadId.set(null);
    this.tasksWorkspaceChannelFilter.set(channelFilter);
    this.tasksWorkspaceCwdFilter.set(cwdFilter);
    this.activeTaskDetailId.set(taskId);
    this.routinesWorkspaceOpen.set(false);
    this.needsYouOpen.set(false);
    this.tasksWorkspaceOpen.set(true);
    this.teamError.set("");
    await this.loadAllTasks();
    if (taskId) {
      void this.loadTaskComments(taskId);
      void this.loadTaskWorktreeStatus(taskId);
    }
  }

  isTaskRunning(task: Task): boolean {
    return Boolean(task.active_session_id && this.running()[task.active_session_id]);
  }

  async dispatchTask(
    task: Task,
    options?: {
      forceHandoff?: boolean;
      threadId?: string | null;
      resumeExistingSession?: boolean;
      feedbackNote?: string;
    },
  ): Promise<{ dispatched: boolean; conflict?: boolean; activeLabel?: string; sessionId?: string; error?: string }> {
    this.taskWorktreeError.set("");
    const fallbackRepo = !task.channel_id && !task.workspace_cwd?.trim() && !task.assignee_bot_id
      ? (this.localCwd() || this.cwd() || "")
      : "";
    try {
      const res = (await this.agent.dispatchTask({
        task_id: task.task_id,
        force_handoff: Boolean(options?.forceHandoff),
        resume_existing_session: Boolean(options?.resumeExistingSession),
        ...(options?.feedbackNote?.trim() ? { feedback_note: options.feedbackNote.trim() } : {}),
        ...(fallbackRepo ? { repo_path: fallbackRepo } : {}),
        permissions: this.configuration().permissions,
      })) as TaskDispatchResult;

      if (!res.dispatched) {
        if (res.conflict) {
          const activeLabel = res.active_label?.trim()
            || (res.active_session_id
              ? (this.sessions().find((s) => s.id === res.active_session_id)?.title || res.active_session_id)
              : "");
          return { dispatched: false, conflict: true, activeLabel };
        }
        const msg = res.error || t("task.dispatch_failed");
        this.taskWorktreeError.set(msg);
        return { dispatched: false, error: msg };
      }

      if (res.worktree_status) {
        this.taskWorktrees.update((all) => ({ ...all, [task.task_id]: res.worktree_status ?? null }));
      }
      await this.loadAllTasks();
      void this.loadTaskComments(task.task_id);
      void this.refreshWorktrees();

      // Standalone (non-channel) tasks open their execution session directly;
      // channel-linked tasks execute silently in the background without hijacking navigation.
      if (!task.channel_id && res.session_id) {
        this.autoOpen = false;
        this.activeTeamChannelId.set(null);
        this.tasksWorkspaceOpen.set(false);
        this.routinesWorkspaceOpen.set(false);
        this.needsYouOpen.set(false);
        this.globalError.set("");
        this.openSession(res.session_id);
      }

      return {
        dispatched: true,
        ...(res.session_id ? { sessionId: res.session_id } : {}),
      };
    } catch (error) {
      const msg = errorMessage(error);
      this.taskWorktreeError.set(msg);
      return { dispatched: false, error: msg };
    }
  }

  openTaskDetail(taskId: string | null): void {
    this.activeTaskDetailId.set(taskId);
    this.taskWorktreeError.set("");
    this.taskWorktreeNotice.set("");
    if (taskId) {
      void this.loadTaskComments(taskId);
      void this.loadTaskWorktreeStatus(taskId);
    }
  }

  async loadTaskWorktreeStatus(taskId: string): Promise<WorktreeStatus | null> {
    try {
      const status = (await this.agent.getTaskWorktreeStatus(taskId)) as WorktreeStatus | null;
      this.taskWorktrees.update((all) => ({ ...all, [taskId]: status ?? null }));
      this.clearTaskWorktreeDiffs(taskId);
      return status ?? null;
    } catch {
      return this.taskWorktrees()[taskId] ?? null;
    }
  }

  clearTaskWorktreeDiffs(taskId: string): void {
    const prefix = `${taskId}:`;
    this.taskWorktreeDiffs.update((all) => {
      let changed = false;
      const next: Record<string, WorktreeFileDiff> = {};
      for (const [k, v] of Object.entries(all)) {
        if (k.startsWith(prefix)) {
          changed = true;
        } else {
          next[k] = v;
        }
      }
      return changed ? next : all;
    });
  }

  async loadTaskWorktreeDiff(
    taskId: string,
    path: string,
    force = false,
  ): Promise<WorktreeFileDiff> {
    const key = `${taskId}:${path}`;
    if (!force) {
      const cached = this.taskWorktreeDiffs()[key];
      if (cached) return cached;
    }
    const diff = (await this.agent.getTaskWorktreeDiff(taskId, path)) as WorktreeFileDiff;
    this.taskWorktreeDiffs.update((all) => ({ ...all, [key]: diff }));
    return diff;
  }

  async prepareTaskWorktree(task: Task, repoPath?: string): Promise<TaskWorktreePrepareResult> {
    this.taskWorktreeBusy.set(task.task_id);
    this.taskWorktreeError.set("");
    try {
      const res = (await this.agent.prepareTaskWorktree({
        task_id: task.task_id,
        ...(repoPath ? { repo_path: repoPath } : {}),
        ...(task.base_branch ? { base_ref: task.base_branch } : {}),
        ...(task.assignee_bot_id ? { bot_id: task.assignee_bot_id } : {}),
      })) as TaskWorktreePrepareResult;
      this.taskWorktrees.update((all) => ({ ...all, [task.task_id]: res.status }));
      await this.loadAllTasks();
      void this.refreshWorktrees();
      return res;
    } finally {
      this.taskWorktreeBusy.set(null);
    }
  }

  async sendBackTeamTask(
    task: Task,
    feedback: string,
  ): Promise<{ dispatched: boolean; conflict?: boolean; activeLabel?: string; error?: string }> {
    const trimmed = feedback.trim();
    if (!trimmed) return { dispatched: false };
    await this.addTaskComment(task.task_id, trimmed, [], false, "human");
    return this.dispatchTask(task, {
      forceHandoff: false,
      resumeExistingSession: true,
      feedbackNote: trimmed,
    });
  }

  async acceptTaskReview(
    task: Task,
    action: TaskReviewAcceptAction,
    commitMessage?: string,
  ): Promise<TaskReviewAcceptResult | null> {
    this.taskWorktreeBusy.set(task.task_id);
    this.taskWorktreeError.set("");
    this.taskWorktreeNotice.set("");
    try {
      const res = (await this.agent.acceptTaskReview({
        task_id: task.task_id,
        action,
        ...(commitMessage?.trim() ? { commit_message: commitMessage.trim() } : {}),
      })) as TaskReviewAcceptResult;
      if (res.merge_result) {
        this.taskWorktreeNotice.set(
          t("task.review.merged_notice", {
            branch: res.merge_result.merged_branch,
            target: res.merge_result.target_branch,
          }),
        );
      } else if (res.kept_dirty_worktree) {
        this.taskWorktreeNotice.set(t("task.review.kept_dirty_notice"));
      } else if (res.branch_retained) {
        this.taskWorktreeNotice.set(t("task.review.kept_branch_notice"));
      }
      await this.loadAllTasks();
      await this.loadTaskComments(task.task_id);
      await this.loadTaskWorktreeStatus(task.task_id);
      void this.refreshWorktrees();
      return res;
    } catch (error) {
      this.taskWorktreeError.set(errorMessage(error));
      return null;
    } finally {
      this.taskWorktreeBusy.set(null);
    }
  }

  async mergeTaskWorktree(task: Task, commitMessage?: string): Promise<WorktreeMergeResult | null> {
    if (!task.worktree_id) return null;
    this.taskWorktreeBusy.set(task.task_id);
    this.taskWorktreeError.set("");
    this.taskWorktreeNotice.set("");
    try {
      const defaultMsg = task.number && task.number > 0
        ? `feat(task-#${task.number}): ${task.title}`
        : `feat: ${task.title}`;
      const res = (await this.agent.worktreeMerge(
        task.worktree_id,
        commitMessage?.trim() || defaultMsg,
        true,
      )) as WorktreeMergeResult;
      if (res.removed_worktree) {
        await this.upsertTask({
          ...task,
          worktree_id: null,
          updated_at_ms: Date.now(),
        });
        this.taskWorktrees.update((all) => ({ ...all, [task.task_id]: null }));
      } else {
        await this.loadTaskWorktreeStatus(task.task_id);
      }
      this.taskWorktreeNotice.set(
        t("task.review.merged_notice", {
          branch: res.merged_branch,
          target: res.target_branch,
        }),
      );
      void this.addTaskComment(
        task.task_id,
        `Accepted & merged branch \`${res.merged_branch}\` into \`${res.target_branch}\` (worktree cleaned up).`,
        [],
        false,
        "system",
      ).catch(() => {});
      void this.refreshWorktrees();
      return res;
    } catch (error) {
      this.taskWorktreeError.set(errorMessage(error));
      return null;
    } finally {
      this.taskWorktreeBusy.set(null);
    }
  }

  async discardTaskWorktree(task: Task, deleteBranch = true): Promise<boolean> {
    if (!task.worktree_id) return false;
    this.taskWorktreeBusy.set(task.task_id);
    this.taskWorktreeError.set("");
    this.taskWorktreeNotice.set("");
    try {
      await this.agent.worktreeDiscard(task.worktree_id, deleteBranch);
      await this.upsertTask({
        ...task,
        worktree_id: null,
        updated_at_ms: Date.now(),
      });
      this.taskWorktrees.update((all) => ({ ...all, [task.task_id]: null }));
      this.taskWorktreeNotice.set(t("task.worktree.discarded_notice"));
      void this.addTaskComment(
        task.task_id,
        t("task.worktree.discarded_comment"),
        [],
        false,
        "system",
      ).catch(() => {});
      void this.refreshWorktrees();
      return true;
    } catch (error) {
      this.taskWorktreeError.set(errorMessage(error));
      return false;
    } finally {
      this.taskWorktreeBusy.set(null);
    }
  }

  openTaskDiffReview(task: Task): void {
    if (task.active_session_id) {
      this.tasksWorkspaceOpen.set(false);
      this.routinesWorkspaceOpen.set(false);
      this.needsYouOpen.set(false);
      this.openSession(task.active_session_id);
      void this.refreshWorktrees();
      this.refreshGitStatus();
      this.rightPanelRequest.set({ kind: "changes", key: `changes-${Date.now()}` });
    } else if (task.channel_id) {
      this.tasksWorkspaceOpen.set(false);
      this.routinesWorkspaceOpen.set(false);
      this.needsYouOpen.set(false);
      void this.openTeamChannel(task.channel_id, task.thread_id ?? null);
    }
  }

  async sendCommentToTaskSession(
    task: Task,
    content: string,
    attachments: TaskAttachment[] = [],
    options?: { keepStatus?: boolean },
  ): Promise<{ sent: boolean; mode?: "session" | "channel"; sessionId?: string; steered?: boolean }> {
    const trimmed = content.trim();
    if (!trimmed && attachments.length === 0) return { sent: false };
    const feedbackNote = trimmed || attachments.map((a) => a.name).join(", ");
    const fallbackRepo = !task.channel_id && !task.workspace_cwd?.trim() && !task.assignee_bot_id
      ? (this.localCwd() || this.cwd() || "")
      : "";
    try {
      const res = (await this.agent.dispatchTask({
        task_id: task.task_id,
        feedback_note: feedbackNote,
        attachments,
        resume_existing_session: true,
        steer_if_running: true,
        keep_status: Boolean(options?.keepStatus),
        ...(fallbackRepo ? { repo_path: fallbackRepo } : {}),
        permissions: this.configuration().permissions,
      })) as TaskDispatchResult;
      if (!res.dispatched) {
        return { sent: false };
      }
      if (res.worktree_status) {
        this.taskWorktrees.update((all) => ({ ...all, [task.task_id]: res.worktree_status ?? null }));
      }
      await this.loadAllTasks();
      return {
        sent: true,
        mode: "session",
        ...(res.session_id ? { sessionId: res.session_id } : {}),
        steered: Boolean(res.steered),
      };
    } catch (error) {
      this.taskWorktreeError.set(errorMessage(error));
      return { sent: false };
    }
  }

  async loadTaskComments(taskId: string): Promise<TaskComment[]> {
    try {
      const list = await this.agent.listTaskComments(taskId) as TaskComment[];
      this.taskComments.update((all) => ({ ...all, [taskId]: list }));
      return list;
    } catch {
      return this.taskComments()[taskId] ?? [];
    }
  }

  async addTaskComment(
    taskId: string,
    content: string,
    attachments: TaskAttachment[] = [],
    notifyChannel = false,
    authorKind?: "human" | "bot" | "system",
  ): Promise<TaskComment> {
    this.teamError.set("");
    const saved = await this.agent.addTaskComment(
      taskId,
      content,
      attachments,
      notifyChannel,
      authorKind,
    ) as TaskComment;
    await this.loadTaskComments(taskId);
    await this.loadAllTasks();
    return saved;
  }

  async deleteTaskComment(taskId: string, commentId: string): Promise<boolean> {
    const deleted = await this.agent.deleteTaskComment(commentId);
    await this.loadTaskComments(taskId);
    await this.loadAllTasks();
    return deleted;
  }

  async uploadTaskAttachment(
    name: string,
    mime: string,
    dataBase64: string,
  ): Promise<TaskAttachment> {
    return await this.agent.uploadTaskAttachment(name, mime, dataBase64) as TaskAttachment;
  }

  async importTaskAttachmentPath(path: string): Promise<TaskAttachment> {
    return await this.agent.importTaskAttachmentPath(path) as TaskAttachment;
  }

  taskAttachmentDataUrl(path: string, mime?: string): string {
    const cached = this.attachmentDataUrlCache()[path];
    if (cached) return cached;
    if (!path || this.pendingAttachmentLoads.has(path)) return "";
    this.pendingAttachmentLoads.add(path);
    void this.agent.teamTaskAttachmentDataUrl(path, mime).then((url) => {
      this.attachmentDataUrlCache.update((all) => ({ ...all, [path]: url }));
    }).catch(() => {}).finally(() => {
      this.pendingAttachmentLoads.delete(path);
    });
    return "";
  }

  clearTeamHighlightMessage(): void {
    this.teamHighlightMessageId.set(null);
  }

  async openTeamChannel(
    channelId: string,
    threadId: string | null = null,
    highlightMessageId: string | null = null,
  ): Promise<void> {
    const previousChannelId = this.activeTeamChannelId();
    this.autoOpen = false;
    this.workMode.set("bot");
    this.tasksWorkspaceOpen.set(false);
    this.routinesWorkspaceOpen.set(false);
    this.needsYouOpen.set(false);
    this.activeTeamChannelId.set(channelId);
    this.activeTeamThreadId.set(threadId);
    this.teamHighlightMessageId.set(highlightMessageId);
    this.teamError.set("");
    this.teamUnread.update((all) => {
      if (!(channelId in all)) return all;
      const next = { ...all };
      delete next[channelId];
      return next;
    });
    if (previousChannelId === null) {
      this.openTeamPanel(channelId);
    }
    await this.refreshTeamChannel(channelId, threadId);
  }

  async refreshTeamChannel(
    channelId: string,
    threadId: string | null = this.activeTeamChannelId() === channelId ? this.activeTeamThreadId() : null,
  ): Promise<void> {
    const key = this.teamRoomKey(channelId, threadId);
    const seq = (this.teamRefreshSeq.get(key) ?? 0) + 1;
    this.teamRefreshSeq.set(key, seq);
    try {
      const [messages, tasks, threads, assignments] = await Promise.all([
        this.agent.listTeamMessages(channelId, 100, threadId) as Promise<TeamMessage[]>,
        this.agent.listTasks(channelId) as Promise<Task[]>,
        this.agent.listTeamThreads(channelId) as Promise<TeamThread[]>,
        this.agent.listAssignments(channelId, 40).catch(() => this.teamAssignments()[channelId] ?? []) as Promise<Assignment[]>,
      ]);
      if (this.teamRefreshSeq.get(key) !== seq) return;
      this.teamMessages.update((all) => ({ ...all, [key]: messages }));
      this.tasks.update((all) => ({ ...all, [channelId]: tasks }));
      this.teamThreads.update((all) => ({ ...all, [channelId]: threads }));
      this.teamAssignments.update((all) => ({ ...all, [channelId]: assignments }));
    } catch (error) {
      if (this.teamRefreshSeq.get(key) === seq) {
        this.teamError.set(errorMessage(error));
      }
    }
  }

  async loadTeamAssignments(channelId: string, limit = 40): Promise<Assignment[]> {
    try {
      const list = await this.agent.listAssignments(channelId, limit) as Assignment[];
      this.teamAssignments.update((all) => ({ ...all, [channelId]: list }));
      return list;
    } catch {
      return this.teamAssignments()[channelId] ?? [];
    }
  }

  async loadAssignmentEvents(assignmentId: string): Promise<AssignmentEvent[]> {
    try {
      const list = await this.agent.listAssignmentEvents(assignmentId) as AssignmentEvent[];
      this.assignmentEvents.update((all) => ({ ...all, [assignmentId]: list }));
      return list;
    } catch {
      return this.assignmentEvents()[assignmentId] ?? [];
    }
  }

  async createTeamThread(channelId: string, title?: string): Promise<TeamThread | null> {
    this.teamError.set("");
    try {
      const created = await this.agent.createTeamThread(channelId, title) as TeamThread;
      await this.openTeamChannel(channelId, created.thread_id);
      return created;
    } catch (error) {
      this.teamError.set(errorMessage(error));
      return null;
    }
  }

  async deleteTeamThread(channelId: string, threadId: string): Promise<boolean> {
    this.teamError.set("");
    try {
      const deleted = await this.agent.deleteTeamThread(threadId);
      if (this.activeTeamChannelId() === channelId && this.activeTeamThreadId() === threadId) {
        this.activeTeamThreadId.set(null);
      }
      await this.refreshTeamChannel(channelId, this.activeTeamThreadId());
      return deleted;
    } catch (error) {
      this.teamError.set(errorMessage(error));
      return false;
    }
  }

  async upsertTeamChannel(channel: TeamChannel, openAfter = true): Promise<TeamChannel> {
    this.teamError.set("");
    const saved = await this.agent.upsertTeamChannel(channel as unknown as Record<string, unknown>) as TeamChannel;
    await this.loadTeamChannels();
    if (openAfter) {
      await this.openTeamChannel(saved.channel_id);
    }
    return saved;
  }

  async deleteTeamChannel(channelId: string): Promise<boolean> {
    const deleted = await this.agent.deleteTeamChannel(channelId);
    if (this.activeTeamChannelId() === channelId) {
      this.activeTeamChannelId.set(null);
      this.activeTeamThreadId.set(null);
    }
    await this.loadTeamChannels();
    return deleted;
  }

  async sendTeamMessage(
    channelId: string,
    content: string,
    options?: {
      threadId?: string | null;
      replyToMessageId?: string | null;
      images?: PendingImage[];
    },
  ): Promise<TeamSendOutcome | null> {
    const trimmed = content.trim();
    const images = options?.images ?? [];
    if (!trimmed && images.length === 0) return null;
    const threadId = options?.threadId !== undefined
      ? options.threadId
      : (this.activeTeamChannelId() === channelId ? this.activeTeamThreadId() : null);
    const key = this.teamRoomKey(channelId, threadId);
    this.teamError.set("");
    this.teamSending.update((all) => ({ ...all, [key]: true }));
    try {
      const outcome = await this.agent.sendTeamMessage(channelId, trimmed, {
        threadId,
        replyToMessageId: options?.replyToMessageId ?? null,
        images,
        wait: false,
      }) as TeamSendOutcome;
      await this.refreshTeamChannel(channelId, threadId);
      return outcome;
    } catch (error) {
      this.teamError.set(errorMessage(error));
      return null;
    } finally {
      this.teamSending.update((all) => ({ ...all, [key]: false }));
    }
  }

  async stopTeamChannel(
    channelId: string,
    threadId: string | null = this.activeTeamChannelId() === channelId ? this.activeTeamThreadId() : null,
  ): Promise<boolean> {
    this.teamError.set("");
    const key = this.teamRoomKey(channelId, threadId);
    try {
      const stopped = await this.agent.stopTeamChannel(channelId, threadId);
      this.teamStreams.update((all) => {
        if (!(key in all)) return all;
        const next = { ...all };
        delete next[key];
        return next;
      });
      return stopped;
    } catch (error) {
      this.teamError.set(errorMessage(error));
      return false;
    }
  }

  async upsertTask(task: Task, statusNote?: string): Promise<Task> {
    this.teamError.set("");
    const saved = await this.agent.upsertTask(
      task as unknown as Record<string, unknown>,
      statusNote,
    ) as Task;
    await this.loadAllTasks();
    if (saved.channel_id && this.activeTeamChannelId() === saved.channel_id && this.workMode() === "bot") {
      await this.refreshTeamChannel(saved.channel_id, this.activeTeamThreadId());
    }
    if (this.activeTaskDetailId() === saved.task_id) {
      await this.loadTaskComments(saved.task_id);
      if (saved.status === "done" || saved.worktree_id !== task.worktree_id) {
        void this.loadTaskWorktreeStatus(saved.task_id);
        void this.refreshWorktrees();
      }
    }
    return saved;
  }

  async deleteTask(_channelId: string, taskId: string): Promise<boolean> {
    const deleted = await this.agent.deleteTask(taskId);
    await this.loadAllTasks();
    return deleted;
  }

  updateBotPrompt(
    botId: string,
    nextPrompt: string,
    options?: { fromSetup?: boolean; sessionId?: string | null },
  ): boolean {
    const existing = this.botById(botId);
    if (!existing) return false;
    const trimmed = nextPrompt.trim();
    const prev = existing.system_prompt;
    if (trimmed !== prev) {
      this.botPromptHistory.update((map) => ({
        ...map,
        [botId]: [...(map[botId] ?? []).slice(-9), prev],
      }));
    }
    this.upsertBot({
      ...existing,
      system_prompt: trimmed,
      updated_at_ms: Date.now(),
    });
    if (options?.fromSetup) {
      this.botSetupBanner.set({
        botId,
        sessionId: options.sessionId ?? this.current(),
        previousPrompt: prev,
        botName: existing.name,
      });
    }
    return true;
  }

  canUndoBotPrompt(botId: string): boolean {
    return (this.botPromptHistory()[botId]?.length ?? 0) > 0;
  }

  undoBotPrompt(botId: string): boolean {
    const existing = this.botById(botId);
    const stack = this.botPromptHistory()[botId] ?? [];
    if (!existing || stack.length === 0) return false;
    const previousPrompt = stack[stack.length - 1];
    this.botPromptHistory.update((map) => ({
      ...map,
      [botId]: stack.slice(0, -1),
    }));
    this.upsertBot({
      ...existing,
      system_prompt: previousPrompt,
      updated_at_ms: Date.now(),
    });
    if (this.botSetupBanner()?.botId === botId) {
      this.botSetupBanner.set(null);
    }
    return true;
  }

  dismissBotSetupBanner(): void {
    this.botSetupBanner.set(null);
  }

  quickCreateBot(input: {
    name: string;
    avatar?: string | null;
    description?: string;
    systemPrompt?: string;
    capabilities?: BotProfile["capabilities"];
  }): BotProfile | null {
    const trimmedName = input.name.trim();
    if (!trimmedName) return null;
    const baseSlug = trimmedName
      .toLowerCase()
      .replace(/[^a-z0-9_-]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 40) || `bot-${Date.now().toString(36)}`;
    let botId = baseSlug;
    let suffix = 2;
    while (this.botById(botId)) {
      botId = `${baseSlug}-${suffix}`;
      suffix += 1;
    }
    const now = Date.now();
    const profile: BotProfile = {
      bot_id: botId,
      name: trimmedName,
      avatar: input.avatar ?? null,
      description: input.description?.trim() ?? "",
      system_prompt: input.systemPrompt?.trim() ?? "",
      provider_id: null,
      model_id: null,
      reasoning_level: null,
      capabilities: input.capabilities ?? {
        session_dispatch: true,
        control_plane: false,
        mcp: true,
        skills: true,
        network: true,
        browser: true,
        desktop: false,
        subagents: false,
      },
      builtin: false,
      created_at_ms: now,
      updated_at_ms: now,
    };
    this.bots.update((list) => [...list, profile]);
    this.upsertBot(profile);
    this.openBotContact(profile.bot_id);
    return profile;
  }

  newTask(): void {
    this.autoOpen = false;
    this.pendingOpenSessionId = null;
    this.pendingSubmission = null;
    this.optimisticUser.set(null);
    this.clearLoadingSession();
    this.activeTeamChannelId.set(null);
    this.tasksWorkspaceOpen.set(false);
    this.routinesWorkspaceOpen.set(false);
    this.needsYouOpen.set(false);
    this.workMode.set("project");
    this.current.set(null);
    this.heroCwd.set(null);
    this.heroRemoteDeviceId.set(null);
    this.heroModelDirty = false;
    this.currentTitle.set(t("store.new_task"));
    this.currentModel.set("");
    this.desiredBotId = null;
    this.heroBotId.set(null);
    this.heroGlobal.set(false);
    this.applyHeroDefaults();
    this.globalError.set("");
  }

  newTaskForBot(botId: string): void {
    this.autoOpen = false;
    this.pendingOpenSessionId = null;
    this.pendingSubmission = null;
    this.optimisticUser.set(null);
    this.clearLoadingSession();
    this.activeTeamChannelId.set(null);
    this.tasksWorkspaceOpen.set(false);
    this.routinesWorkspaceOpen.set(false);
    this.needsYouOpen.set(false);
    this.workMode.set("bot");
    this.current.set(null);
    this.heroBotId.set(botId);
    this.heroCwd.set(null);
    this.heroGlobal.set(false);
    this.heroModelDirty = false;
    this.currentTitle.set(t("store.new_task"));
    this.currentModel.set("");
    this.applyBotHeroDefaults(botId);
    this.globalError.set("");
  }

  newGlobalTask(botId?: string | null): void {
    this.autoOpen = false;
    this.pendingOpenSessionId = null;
    this.pendingSubmission = null;
    this.optimisticUser.set(null);
    this.clearLoadingSession();
    this.current.set(null);
    this.heroCwd.set(null);
    this.heroGlobal.set(true);
    if (botId !== undefined) this.heroBotId.set(botId);
    this.heroModelDirty = false;
    this.currentTitle.set(t("store.new_task"));
    this.currentModel.set("");
    this.applyHeroDefaults();
    this.globalError.set("");
  }

  private applyBotHeroDefaults(botId: string): void {
    const bot = this.botById(botId);
    if (bot && !this.heroModelDirty) {
      this.heroConfiguration.update((configuration) => ({
        ...configuration,
        providerId: bot.provider_id ?? configuration.providerId,
        modelId: bot.model_id ?? configuration.modelId,
        reasoningLevel: bot.reasoning_level ?? configuration.reasoningLevel,
        botId: bot.bot_id,
      }));
    }
  }

  selectHeroBot(botId: string | null): void {
    this.autoOpen = false;
    this.heroBotId.set(botId);
    const bot = this.botById(botId);
    if (bot) this.applyBotHeroDefaults(bot.bot_id);
  }

  setHeroGlobal(global: boolean): void {
    this.autoOpen = false;
    this.heroGlobal.set(global);
    if (global) {
      this.heroCwd.set(null);
    }
    this.applyHeroDefaults();
  }

  botById(botId: string | null | undefined): BotProfile | null {
    if (!botId) return null;
    return this.bots().find((bot) => bot.bot_id === botId) ?? null;
  }

  upsertBot(bot: BotProfile): void {
    this.command({ UpsertBot: { bot } });
    if (this.relayStatus()?.configured) {
      void this.syncBots();
    }
  }

  deleteBot(botId: string): void {
    if (this.heroBotId() === botId) this.heroBotId.set(null);
    this.command({ DeleteBot: { bot_id: botId } });
    if (this.relayStatus()?.configured) {
      void this.syncBots();
    }
  }

  bindSessionWorkspace(sessionId: string, cwd: string | null, remoteDeviceId: string | null = null): void {
    this.command(
      {
        BindSessionWorkspace: {
          session_id: sessionId,
          cwd,
          ...(cwd && remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
        },
      },
      sessionId,
    );
  }

  async syncBots(): Promise<boolean> {
    this.botSyncBusy.set(true);
    this.botSyncNotice.set("");
    try {
      await this.agent.relaySyncBots();
      this.botSyncNotice.set(t("settings.bots.sync_success"));
      return true;
    } catch (error) {
      this.botSyncNotice.set(errorMessage(error));
      return false;
    } finally {
      this.botSyncBusy.set(false);
    }
  }

  remoteDeviceById(id: string | null | undefined): RemoteDeviceRecord | null {
    if (!id) return null;
    return this.remoteDevices().find((device) => device.id === id) ?? null;
  }

  connectedRemoteDevices(): RemoteDeviceRecord[] {
    return this.remoteDevices().filter((device) => device.status === "connected");
  }

  activeRemoteDeviceId(): string | null {
    const currentId = this.current();
    if (currentId) {
      const cfg = this.configurations()[currentId];
      if (cfg?.global) return null;
      return cfg?.remoteDeviceId ?? this.remoteDeviceId();
    }
    if (this.heroGlobal()) return null;
    return this.heroCwd() ? this.heroRemoteDeviceId() : this.remoteDeviceId();
  }

  activeRemoteDevice(): RemoteDeviceRecord | null {
    return this.remoteDeviceById(this.activeRemoteDeviceId());
  }

  private static isPrivateBotWorkspace(cwd: string, botId: string | null): boolean {
    if (!cwd || !botId) return false;
    const normalized = cwd.replace(/\\/g, "/").replace(/\/+$/, "");
    return normalized.endsWith(`/workspaces/bots/${botId}`);
  }

  selectHeroWorkspace(cwd: string | null, remoteDeviceId: string | null = null): void {
    this.autoOpen = false;
    this.heroCwd.set(cwd);
    this.heroRemoteDeviceId.set(cwd ? (remoteDeviceId ?? null) : null);
    const inBot = this.workMode() === "bot";
    this.heroGlobal.set(false);
    this.applyHeroDefaults();
    const currentSid = this.current();
    if (currentSid && inBot) {
      this.bindSessionWorkspace(currentSid, cwd, cwd ? remoteDeviceId : null);
    }
  }

  refreshGitStatus(): boolean {
    const diff = this.gitDiff();
    if (diff) this.openGitDiff(diff.path, diff.staged);
    const remoteDeviceId = this.remoteDeviceId();
    if (!remoteDeviceId) {
      const repoFilter = this.workMode() === "bot"
        ? null
        : (this.cwd() && this.cwd() !== "." ? this.cwd() : null);
      void this.refreshWorktrees(repoFilter);
    } else {
      this.worktrees.set([]);
    }
    void this.refreshGitPrStatus();
    return this.command({
      GitStatus: {
        cwd: this.cwd(),
        ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
      },
    });
  }

  async refreshGitPrStatus(): Promise<GitPrStatus | null> {
    const cwd = this.cwd();
    const remoteDeviceId = this.remoteDeviceId();
    const seq = ++this.gitPrStatusSeq;
    if (!cwd || cwd === ".") {
      this.gitPrStatus.set(null);
      return null;
    }
    try {
      const res = (await this.agent.gitPrStatus(cwd, remoteDeviceId)) as GitPrStatus | null;
      if (seq !== this.gitPrStatusSeq) return this.gitPrStatus();
      this.gitPrStatus.set(res && typeof res.number === "number" ? res : null);
      return this.gitPrStatus();
    } catch {
      if (seq === this.gitPrStatusSeq) this.gitPrStatus.set(null);
      return null;
    }
  }

  clearGitFeedback(): void {
    this.gitActionError.set("");
    this.gitActionNotice.set("");
  }

  async gitStage(paths: string[]): Promise<boolean> {
    if (this.gitActionBusy()) return false;
    this.gitActionBusy.set(true);
    this.clearGitFeedback();
    try {
      await this.agent.gitStage(this.cwd(), paths, this.remoteDeviceId());
      const openDiff = this.gitDiff();
      if (openDiff && !openDiff.staged && (paths.length === 0 || paths.includes(openDiff.path))) {
        this.closeGitDiff();
      }
      this.refreshGitStatus();
      return true;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return false;
    } finally {
      this.gitActionBusy.set(false);
    }
  }

  async gitUnstage(paths: string[]): Promise<boolean> {
    if (this.gitActionBusy()) return false;
    this.gitActionBusy.set(true);
    this.clearGitFeedback();
    try {
      await this.agent.gitUnstage(this.cwd(), paths, this.remoteDeviceId());
      const openDiff = this.gitDiff();
      if (openDiff && openDiff.staged && (paths.length === 0 || paths.includes(openDiff.path))) {
        this.closeGitDiff();
      }
      this.refreshGitStatus();
      return true;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return false;
    } finally {
      this.gitActionBusy.set(false);
    }
  }

  async gitDiscard(paths: string[]): Promise<boolean> {
    if (this.gitActionBusy() || paths.length === 0) return false;
    this.gitActionBusy.set(true);
    this.clearGitFeedback();
    try {
      await this.agent.gitDiscard(this.cwd(), paths, this.remoteDeviceId());
      const openDiff = this.gitDiff();
      if (openDiff && !openDiff.staged && paths.includes(openDiff.path)) {
        this.closeGitDiff();
      }
      this.gitActionNotice.set(t("right_panel.git.discarded", { count: paths.length }));
      this.refreshGitStatus();
      return true;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return false;
    } finally {
      this.gitActionBusy.set(false);
    }
  }

  async gitCommit(message: string): Promise<GitCommitInfo | null> {
    const trimmed = message.trim();
    if (this.gitActionBusy() || !trimmed) return null;
    this.gitActionBusy.set(true);
    this.clearGitFeedback();
    try {
      const commit = (await this.agent.gitCommit(this.cwd(), trimmed, this.remoteDeviceId())) as GitCommitInfo;
      const shortSha = (commit.sha || "").slice(0, 7);
      this.gitActionNotice.set(t("right_panel.git.committed", { sha: shortSha, subject: commit.subject }));
      const openDiff = this.gitDiff();
      if (openDiff?.staged) this.closeGitDiff();
      this.refreshGitStatus();
      return commit;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return null;
    } finally {
      this.gitActionBusy.set(false);
    }
  }

  async gitPush(): Promise<GitPushResult | null> {
    if (this.gitActionBusy()) return null;
    this.gitActionBusy.set(true);
    this.clearGitFeedback();
    try {
      const res = (await this.agent.gitPush(this.cwd(), this.remoteDeviceId())) as GitPushResult;
      this.gitActionNotice.set(t("right_panel.git.pushed", { upstream: res.upstream || res.branch }));
      this.refreshGitStatus();
      void this.refreshGitPrStatus();
      return res;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return null;
    } finally {
      this.gitActionBusy.set(false);
    }
  }

  async gitFetch(): Promise<GitSyncResult | null> {
    if (this.gitActionBusy()) return null;
    this.gitActionBusy.set(true);
    this.clearGitFeedback();
    try {
      const res = (await this.agent.gitFetch(this.cwd(), this.remoteDeviceId())) as GitSyncResult;
      this.gitActionNotice.set(
        res.behind > 0
          ? t("right_panel.git.fetched_behind", { count: res.behind })
          : t("right_panel.git.fetched_up_to_date"),
      );
      this.refreshGitStatus();
      return res;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return null;
    } finally {
      this.gitActionBusy.set(false);
    }
  }

  async gitPull(rebase = false): Promise<GitSyncResult | null> {
    if (this.gitActionBusy()) return null;
    this.gitActionBusy.set(true);
    this.clearGitFeedback();
    try {
      const res = (await this.agent.gitPull(this.cwd(), rebase, this.remoteDeviceId())) as GitSyncResult;
      this.gitActionNotice.set(t(rebase ? "right_panel.git.pulled_rebase" : "right_panel.git.pulled"));
      this.refreshGitStatus();
      void this.refreshGitPrStatus();
      return res;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return null;
    } finally {
      this.gitActionBusy.set(false);
    }
  }

  async gitCreateBranch(name: string, startPoint?: string | null): Promise<string | null> {
    if (this.gitActionBusy()) return null;
    this.gitActionBusy.set(true);
    this.clearGitFeedback();
    try {
      const res = await this.agent.gitCreateBranch(this.cwd(), name, startPoint, this.remoteDeviceId());
      const branch = res.branch;
      this.gitStatus.update((prev) => (prev ? { ...prev, branch } : prev));
      const branches = this.gitBranches();
      if (!branches.includes(branch)) {
        this.gitBranches.set([branch, ...branches]);
      }
      this.gitPrStatus.set(null);
      this.gitActionNotice.set(t("right_panel.git.branch_created", { branch }));
      this.refreshGitStatus();
      return branch;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return null;
    } finally {
      this.gitActionBusy.set(false);
    }
  }

  async gitDeleteBranch(name: string): Promise<boolean> {
    if (this.gitActionBusy()) return false;
    this.gitActionBusy.set(true);
    this.clearGitFeedback();
    try {
      await this.agent.gitDeleteBranch(this.cwd(), name, this.remoteDeviceId());
      this.gitBranches.set(this.gitBranches().filter((b) => b !== name));
      this.gitActionNotice.set(t("right_panel.git.branch_deleted", { branch: name }));
      return true;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return false;
    } finally {
      this.gitActionBusy.set(false);
    }
  }

  async gitDraftPr(): Promise<GitPrDraft | null> {
    this.gitActionError.set("");
    try {
      return (await this.agent.gitDraftPr(this.cwd(), this.remoteDeviceId())) as GitPrDraft;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return null;
    }
  }

  async gitCreatePr(input: {
    title: string;
    body: string;
    base?: string | null;
    draft?: boolean;
    pushIfNeeded?: boolean;
  }): Promise<GitPrStatus | null> {
    if (this.gitActionBusy()) return null;
    this.gitActionBusy.set(true);
    this.clearGitFeedback();
    try {
      const pr = (await this.agent.gitCreatePr(
        this.cwd(),
        {
          title: input.title,
          body: input.body,
          base: input.base ?? null,
          draft: input.draft ?? false,
          push_if_needed: input.pushIfNeeded ?? true,
        },
        this.remoteDeviceId(),
      )) as GitPrStatus;
      this.gitPrStatus.set(pr);
      this.gitActionNotice.set(t("right_panel.git.pr_created", { number: pr.number }));
      this.refreshGitStatus();
      return pr;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return null;
    } finally {
      this.gitActionBusy.set(false);
    }
  }

  async gitDraftCommitMessage(): Promise<string | null> {
    if (this.gitActionBusy()) return null;
    this.gitActionBusy.set(true);
    this.gitActionError.set("");
    try {
      const res = await this.agent.gitDraftCommitMessage(this.cwd(), this.remoteDeviceId());
      return res.message ?? null;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return null;
    } finally {
      this.gitActionBusy.set(false);
    }
  }

  async diagnosePrCiFailure(): Promise<boolean> {
    if (this.prCiDiagnosing()) return false;
    const cwd = this.cwd();
    const remoteDeviceId = this.remoteDeviceId();
    if (!cwd || cwd === ".") {
      this.gitActionError.set(t("right_panel.git.ci_diagnose_no_pr"));
      return false;
    }
    this.prCiDiagnosing.set(true);
    this.clearGitFeedback();
    try {
      const raw = (await this.agent.gitPrFailedLogs(cwd, remoteDeviceId)) as
        | (GitPrFailedLogs & { number?: number; title?: string; url?: string })
        | null;
      const prNumber = typeof raw?.prNumber === "number" ? raw.prNumber : raw?.number;
      if (!raw || typeof prNumber !== "number") {
        this.gitActionError.set(t("right_panel.git.ci_diagnose_no_pr"));
        return false;
      }
      const report: GitPrFailedLogs = {
        prNumber,
        prTitle: raw.prTitle ?? raw.title ?? "",
        prUrl: raw.prUrl ?? raw.url ?? "",
        failedChecks: Array.isArray(raw.failedChecks) ? raw.failedChecks : [],
        truncated: Boolean(raw.truncated),
      };
      const failedChecks = report.failedChecks;
      if (failedChecks.length === 0) {
        this.gitActionNotice.set(t("right_panel.git.ci_diagnose_empty", { number: report.prNumber }));
        return false;
      }
      const markdown = formatPrCiFailureMarkdown(report);
      const sent = this.sendReviewFeedbackToCurrentSession(markdown);
      if (sent) {
        this.gitActionNotice.set(
          t("right_panel.git.ci_diagnose_sent", {
            count: failedChecks.length,
            number: report.prNumber,
          }),
        );
      }
      return sent;
    } catch (error) {
      this.gitActionError.set(errorMessage(error));
      return false;
    } finally {
      this.prCiDiagnosing.set(false);
    }
  }

  sendReviewFeedbackToCurrentSession(markdown: string, delivery?: MessageDelivery): boolean {
    const content = markdown.trim();
    if (!content) return false;
    const sessionId = this.current();
    if (!sessionId) {
      this.gitActionError.set(t("right_panel.review.no_session"));
      return false;
    }
    if (this.projectTrustRequired()) {
      this.requestProjectTrust();
      return false;
    }
    const configuration = this.configuration();
    const running = this.running()[sessionId] ?? false;
    const requestedDelivery = delivery ?? this.config()?.default_delivery ?? "queue";
    const ok = this.command({
      SendMessage: {
        session_id: sessionId,
        content,
        files: [],
        images: [],
        permissions: configuration.permissions,
        delivery: running ? requestedDelivery : "queue",
      },
    });
    if (ok) {
      this.gitActionError.set("");
      this.gitActionNotice.set(t("right_panel.review.sent"));
    }
    return ok;
  }

  async refreshWorktrees(repoRoot?: string | null): Promise<WorktreeStatus[]> {
    try {
      const rows = (await this.agent.worktreeList(repoRoot ?? null)) as WorktreeStatus[];
      this.worktrees.set(Array.isArray(rows) ? rows : []);
      return this.worktrees();
    } catch {
      return this.worktrees();
    }
  }

  refreshGitInfo(): boolean {
    const cwd = this.cwd();
    if (!cwd || cwd === ".") return false;
    const remoteDeviceId = this.remoteDeviceId();
    return this.command({
      GitInfo: {
        cwd,
        ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
      },
    });
  }

  checkoutBranch(branch: string): boolean {
    const trimmed = branch.trim();
    const cwd = this.cwd();
    if (!trimmed || !cwd || cwd === ".") return false;
    const remoteDeviceId = this.remoteDeviceId();
    this.clearGitFeedback();
    return this.command({
      CheckoutBranch: {
        cwd,
        branch: trimmed,
        ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
      },
    });
  }

  insertReviewFeedbackIntoComposer(markdown: string): boolean {
    const content = markdown.trim();
    if (!content) return false;
    const existing = this.draft().trim();
    this.draft.set(existing ? `${existing}\n\n${content}` : content);
    return true;
  }

  async openWorktreeFileDiff(id: string, path: string): Promise<boolean> {
    this.worktreeError.set("");
    try {
      const res = (await this.agent.worktreeDiff(id, path)) as WorktreeFileDiff;
      this.gitDiff.set({
        cwd: this.cwd(),
        path: res.path || path,
        staged: false,
        diff: res.diff ?? "",
        note: res.note ?? null,
        old_content: res.old_content ?? null,
        new_content: res.new_content ?? null,
      });
      return true;
    } catch (error) {
      this.worktreeError.set(errorMessage(error));
      return false;
    }
  }

  async mergeWorktree(id: string, commitMessage?: string, cleanup = true): Promise<WorktreeMergeResult | null> {
    this.worktreeBusy.set(id);
    this.worktreeError.set("");
    this.worktreeNotice.set("");
    try {
      const res = (await this.agent.worktreeMerge(id, commitMessage, cleanup)) as WorktreeMergeResult;
      this.worktreeNotice.set(
        t("right_panel.worktree.merged", {
          branch: res.merged_branch,
          target: res.target_branch,
        }),
      );
      await this.refreshWorktrees(this.workMode() === "bot" ? null : this.cwd());
      this.refreshGitStatus();
      return res;
    } catch (error) {
      this.worktreeError.set(errorMessage(error));
      return null;
    } finally {
      this.worktreeBusy.set(null);
    }
  }

  async discardWorktree(id: string, deleteBranch = true): Promise<boolean> {
    this.worktreeBusy.set(id);
    this.worktreeError.set("");
    this.worktreeNotice.set("");
    try {
      await this.agent.worktreeDiscard(id, deleteBranch);
      this.worktreeNotice.set(t("right_panel.worktree.discarded"));
      await this.refreshWorktrees(this.workMode() === "bot" ? null : this.cwd());
      this.refreshGitStatus();
      return true;
    } catch (error) {
      this.worktreeError.set(errorMessage(error));
      return false;
    } finally {
      this.worktreeBusy.set(null);
    }
  }

  async pruneMergedWorktrees(deleteBranches = true): Promise<WorktreePruneResult | null> {
    if (this.worktreePruning()) return null;
    this.worktreePruning.set(true);
    this.worktreeError.set("");
    this.worktreeNotice.set("");
    const repoFilter = this.workMode() === "bot"
      ? null
      : (this.cwd() && this.cwd() !== "." ? this.cwd() : null);
    try {
      const res = (await this.agent.worktreePrune(repoFilter, deleteBranches)) as WorktreePruneResult;
      const removed = Array.isArray(res?.removed_ids) ? res.removed_ids.length : 0;
      const reclaimed = formatDiskBytes(typeof res?.reclaimed_bytes === "number" ? res.reclaimed_bytes : 0);
      const skipped =
        (Array.isArray(res?.skipped_dirty_ids) ? res.skipped_dirty_ids.length : 0) +
        (Array.isArray(res?.skipped_unmerged_ids) ? res.skipped_unmerged_ids.length : 0) +
        (Array.isArray(res?.skipped_active_ids) ? res.skipped_active_ids.length : 0);
      if (removed === 0) {
        this.worktreeNotice.set(t("right_panel.worktree.prune_nothing"));
      } else if (skipped > 0) {
        this.worktreeNotice.set(
          t("right_panel.worktree.pruned_with_skipped", {
            removed,
            reclaimed,
            skipped,
          }),
        );
      } else {
        this.worktreeNotice.set(
          t("right_panel.worktree.pruned_notice", {
            removed,
            reclaimed,
          }),
        );
      }
      if (Array.isArray(res?.skipped_errors) && res.skipped_errors.length > 0) {
        this.worktreeError.set(res.skipped_errors.join("; "));
      }
      await this.refreshWorktrees(repoFilter);
      return res;
    } catch (error) {
      this.worktreeError.set(errorMessage(error));
      return null;
    } finally {
      this.worktreePruning.set(false);
    }
  }

  openGitDiff(path: string, staged: boolean): boolean {
    const remoteDeviceId = this.remoteDeviceId();
    return this.command({
      GitDiff: {
        cwd: this.cwd(),
        path,
        staged,
        ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
      },
    });
  }

  closeGitDiff(): void {
    this.gitDiff.set(null);
  }

  private applyHeroDefaults(): void {
    const cwd = this.heroCwd() ?? this.cwd();
    const remoteDeviceId = this.heroCwd() ? this.heroRemoteDeviceId() : this.remoteDeviceId();
    const seed = this.sessions()
      .filter((session) =>
        !session.archived
        && session.cwd === cwd
        && (session.remote_device_id ?? null) === (remoteDeviceId ?? null)
      )
      .sort((a, b) => b.updated_at - a.updated_at)[0];
    if (seed) {
      this.heroConfiguration.update((configuration) => ({
        ...configuration,
        permissions: seed.permissions ?? configuration.permissions,
        reasoningLevel: seed.reasoning_level ?? null,
        ...(this.heroModelDirty ? {} : {
          providerId: seed.provider_id ?? null,
          modelId: seed.model_id ?? null,
        }),
      }));
    }
    this.syncCurrentModelName();
  }

  private clearLoadingSession(): void {
    if (this.cachedSwitchTimer) {
      clearTimeout(this.cachedSwitchTimer);
      this.cachedSwitchTimer = null;
    }
    if (this.loadingSessionId() !== null) {
      this.loadingSessionId.set(null);
    }
  }

  openSession(sessionId: string): void {
    this.autoOpen = false;
    this.pendingSubmission = null;
    this.optimisticUser.set(null);
    this.activeTeamChannelId.set(null);
    this.tasksWorkspaceOpen.set(false);
    this.routinesWorkspaceOpen.set(false);
    this.needsYouOpen.set(false);
    const meta = this.sessions().find((item) => item.id === sessionId);
    if (meta) {
      if (meta.bot_id) {
        this.workMode.set("bot");
        this.desiredBotId = meta.bot_id;
        this.heroBotId.set(meta.bot_id);
      } else {
        this.workMode.set("project");
        this.desiredBotId = null;
        this.heroBotId.set(null);
      }
    }
    this.markSessionRead(sessionId);
    this.pendingOpenSessionId = sessionId;
    const cachedCount = this.items()[sessionId]?.length ?? 0;
    const alreadyCurrent = this.current() === sessionId && this.loadingSessionId() === null;
    if (this.cachedSwitchTimer) {
      clearTimeout(this.cachedSwitchTimer);
      this.cachedSwitchTimer = null;
    }
    if (!alreadyCurrent) {
      this.currentTitle.set(meta?.title || t("store.current_session"));
      if (cachedCount === 0) {
        this.loadingSessionId.set(sessionId);
      } else if (cachedCount >= 60) {
        // Yield one frame so the active highlight and loading skeleton paint
        // before mounting a large cached transcript.
        this.loadingSessionId.set(sessionId);
        this.cachedSwitchTimer = setTimeout(() => {
          this.cachedSwitchTimer = null;
          if (this.loadingSessionId() === sessionId) {
            batch(() => {
              this.current.set(sessionId);
              this.loadingSessionId.set(null);
            });
          }
        }, 16);
      } else {
        batch(() => {
          this.loadingSessionId.set(null);
          this.current.set(sessionId);
        });
      }
    }
    try {
      this.agent.openSession(sessionId);
    } catch (error) {
      if (this.pendingOpenSessionId === sessionId) this.pendingOpenSessionId = null;
      if (this.loadingSessionId() === sessionId) this.clearLoadingSession();
      this.globalError.set(errorMessage(error));
    }
  }

  newTaskInWorkspace(path: string, remoteDeviceId: string | null = null): void {
    this.newTask();
    this.selectHeroWorkspace(path, remoteDeviceId);
  }

  setSessionPinned(sessionId: string, pinned: boolean): void {
    this.updateSessionMeta(sessionId, { pinned });
  }

  setSessionArchived(sessionId: string, archived: boolean): void {
    this.updateSessionMeta(sessionId, { archived });
  }

  renameSession(sessionId: string, title: string): void {
    if (this.updateSessionMeta(sessionId, { title }) && this.current() === sessionId) {
      this.currentTitle.set(title);
    }
  }

  regenerateSessionTitle(sessionId: string): void {
    this.command({ RegenerateTitle: { session_id: sessionId } });
  }

  deleteSession(sessionId: string): void {
    if (this.loadingSessionId() === sessionId) {
      this.clearLoadingSession();
    }
    for (const key of this.pendingTextDeltas.keys()) {
      if (key.startsWith(`${sessionId}\0`)) this.pendingTextDeltas.delete(key);
    }
    this.markSessionRead(sessionId);
    this.approvals.update((all) => {
      if (!all[sessionId]) return all;
      const next = { ...all };
      delete next[sessionId];
      return next;
    });
    this.questions.update((all) => {
      if (!all[sessionId]) return all;
      const next = { ...all };
      delete next[sessionId];
      return next;
    });
    if (this.command({ DeleteSession: { session_id: sessionId } }) && this.current() === sessionId) {
      this.newTask();
    }
  }

  addWorkspace(path: string, remoteDeviceId: string | null = null): void {
    this.command({
      AddWorkspace: {
        path,
        ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
      },
    });
  }

  removeWorkspace(path: string, remoteDeviceId: string | null = null): void {
    this.command({
      RemoveWorkspace: {
        path,
        ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
      },
    });
  }

  renameWorkspace(path: string, alias: string | null, remoteDeviceId: string | null = null): void {
    this.command({
      RenameWorkspace: {
        path,
        alias,
        ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
      },
    });
  }

  private updateSessionMeta(
    sessionId: string,
    changes: { pinned?: boolean; archived?: boolean; title?: string },
  ): boolean {
    return this.command({
      UpdateSessionMeta: {
        session_id: sessionId,
        pinned: changes.pinned ?? null,
        archived: changes.archived ?? null,
        title: changes.title ?? null,
      },
    });
  }

  configuration(): SessionConfiguration {
    const sessionId = this.current();
    return (sessionId && this.configurations()[sessionId]) || this.heroConfiguration();
  }

  currentQueue(): QueueState {
    const sessionId = this.current();
    return (sessionId && this.queues()[sessionId]) || EMPTY_QUEUE;
  }

  /** Providers contributed by enabled packages. They are runtime-only: the
   * persisted config never contains them, and their ids are namespaced so a
   * plugin cannot shadow a user provider. The backend applies the same rules
   * when it resolves a session model. */
  pluginProviders(): ProviderConfig[] {
    return pluginProviderConfigs(this.pluginPackages(), this.pluginRuntimeContributions());
  }

  modelOptions() {
    return [...(this.config()?.providers ?? []), ...this.pluginProviders()].flatMap((provider) =>
      provider.enabled
        ? provider.models.filter((model) => model.enabled).map((model) => ({ provider, model }))
        : [],
    );
  }

  selectedModel() {
    const configuration = this.configuration();
    const providerId = configuration.providerId ?? this.config()?.default_provider;
    const modelId = configuration.modelId ?? this.config()?.default_model;
    return this.modelOptions().find(
      ({ provider, model }) => provider.id === providerId && model.id === modelId,
    );
  }

  reasoningOptions(): { id: string; label: string }[] {
    const model = this.selectedModel()?.model;
    return (model?.reasoning_levels ?? []).map((id) => ({
      id,
      label: model?.reasoning_labels?.[id] ?? id,
    }));
  }

  selectModel(providerId: string, modelId: string): void {
    const selected = this.modelOptions().find(
      ({ provider, model }) => provider.id === providerId && model.id === modelId,
    );
    if (!selected) return;
    const levels = selected.model.reasoning_levels ?? [];
    const previous = this.configuration().reasoningLevel;
    const reasoningLevel = selected.model.default_reasoning_level ??
      (previous && levels.includes(previous)
        ? previous
        : previous
          ? (levels.find((level) => !["none", "off", "disabled"].includes(level)) ?? null)
          : null);
    const sessionId = this.current();
    if (!sessionId) this.heroModelDirty = true;
    this.updateConfiguration({ providerId, modelId, reasoningLevel });
    this.syncCurrentModelName();
    if (sessionId) {
      this.command({ SetModel: { session_id: sessionId, provider_id: providerId, model_id: modelId, reasoning_level: reasoningLevel } });
    }
  }

  setReasoning(reasoningLevel: string | null): void {
    this.updateConfiguration({ reasoningLevel });
    const sessionId = this.current();
    if (sessionId) this.command({ SetReasoning: { session_id: sessionId, reasoning_level: reasoningLevel } });
  }

  setPermissions(permissions: PermissionSettings): void {
    this.updateConfiguration({ permissions });
    const sessionId = this.current();
    if (sessionId) this.command({ SetPermissions: { session_id: sessionId, permissions } });
  }

  setPlanMode(planEnabled: boolean): void {
    this.updateConfiguration({ planEnabled });
    const sessionId = this.current();
    if (sessionId) this.command({ SetPlanMode: { session_id: sessionId, enabled: planEnabled } });
  }

  send(delivery?: MessageDelivery): void {
    let text = this.draft().trim();
    const files = this.draftFiles();
    const skills = this.draftSkills();
    const referencedSessions = this.draftSessions();
    const images = this.draftImages().map(({ bytes, mime }) => ({ bytes, mime }));
    if (!text && images.length === 0 && referencedSessions.length === 0) return;
    const sessionId = this.current();
    if (sessionId && (this.questions()[sessionId] || (this.approvals()[sessionId] ?? []).length > 0)) {
      return;
    }
    if (this.projectTrustRequired()) {
      this.requestProjectTrust();
      return;
    }
    const running = sessionId ? (this.running()[sessionId] ?? false) : false;
    const slash = parseSlashCommand(text);
    if (slash?.name === "/btw") {
      if (!sessionId) {
        this.globalError.set(t("store.error.send_first"));
        return;
      }
      this.openSideQuestion();
      if (slash.instruction) {
        this.sendSideQuestion(slash.instruction);
      }
      this.clearDraft();
      return;
    }
    if (slash?.name === "/plan") {
      const instruction = slash.instruction;
      if (instruction?.toLowerCase() === "on" || instruction?.toLowerCase() === "off") {
        this.setPlanMode(instruction.toLowerCase() === "on");
        this.draft.set("");
        return;
      }
      this.setPlanMode(instruction ? true : !this.configuration().planEnabled);
      if (!instruction) {
        this.draft.set("");
        return;
      }
      text = instruction;
    } else if (slash?.name === "/setup") {
      if (running) {
        this.globalError.set(t("store.error.stop_turn_first"));
        return;
      }
      const bot = this.activeBot();
      if (!bot) {
        this.globalError.set(t("bot.setup.requires_bot"));
        return;
      }
      const instruction = slash.instruction?.trim();
      if (instruction) {
        const merged = bot.system_prompt
          ? `${bot.system_prompt}\n\n${instruction}`
          : instruction;
        this.updateBotPrompt(bot.bot_id, merged, { fromSetup: true, sessionId });
        text = t("bot.setup.confirm_prompt", { name: bot.name, instruction });
      } else {
        text = t("bot.setup.interview_prompt", { name: bot.name });
      }
    } else if (slash) {
      if (running) {
        this.globalError.set(t("store.error.stop_turn_first"));
        return;
      }
      if (slash.name === "/clear") {
        if (!sessionId) {
          this.clearDraft();
          return;
        }
        if (this.command({ ClearContext: { session_id: sessionId } }, sessionId)) {
          this.clearDraft();
        }
        return;
      }
      if (!sessionId) {
        this.globalError.set(t("store.error.send_first"));
        return;
      }
      if (this.command({ Compact: { session_id: sessionId, instruction: slash.instruction ?? null } })) {
        this.clearDraft();
      }
      return;
    }
    const configuration = this.configuration();
    const requestedDelivery = delivery ?? this.config()?.default_delivery ?? "queue";
    let expertBotId = this.draftExpertBotId();
    // Plain-text fallback: if the user typed or pasted `@BotName ...` in a Project
    // session without clicking the mention popup, still route to that @Expert Bot.
    if (!expertBotId && sessionId && !this.activeBot()) {
      const leadingMention = text.match(/^@([^\s@]+)/);
      if (leadingMention) {
        const handle = leadingMention[1]!.toLowerCase();
        const matched = this.bots().find(
          (b) => b.bot_id.toLowerCase() === handle || b.name.toLowerCase() === handle,
        );
        if (matched) {
          expertBotId = matched.bot_id;
        }
      }
    }
    if (sessionId && expertBotId && !this.activeBot()) {
      const bot = this.botById(expertBotId);
      const escapedId = expertBotId.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      const escapedName = (bot?.name ?? "").replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      let cleanedPrompt = text.replace(new RegExp(`@${escapedId}\\b`, "gi"), "").trim();
      if (escapedName) {
        cleanedPrompt = cleanedPrompt.replace(new RegExp(`@${escapedName}\\b`, "gi"), "").trim();
      }
      if (!cleanedPrompt) cleanedPrompt = text;
      const savedDraft = this.draft();
      const savedFiles = [...files];
      this.clearDraft();
      this.globalError.set("");
      void this.invokeProjectExpert(sessionId, expertBotId, cleanedPrompt, files, savedDraft, savedFiles);
      return;
    }
    if (sessionId) {
      const payload = referencedSessions.length > 0
        ? {
            SendMessageWithReferences: {
              session_id: sessionId,
              content: text,
              files,
              skills,
              referenced_sessions: referencedSessions,
              images,
              permissions: configuration.permissions,
              delivery: running ? requestedDelivery : "queue",
            },
          }
        : {
            SendMessage: {
              session_id: sessionId,
              content: text,
              files,
              skills,
              images,
              permissions: configuration.permissions,
              delivery: running ? requestedDelivery : "queue",
            },
          };
      if (this.command(payload)) {
        if (!running) {
          const fromHero = (this.items()[sessionId]?.length ?? 0) === 0;
          this.setOptimisticSend(sessionId, text, files, skills, fromHero);
        }
        this.clearDraft();
      }
      return;
    }
    const inBotMode = this.workMode() === "bot";
    const resolvedBotId = inBotMode ? (this.heroBotId() ?? this.bots()[0]?.bot_id ?? null) : null;
    if (inBotMode && resolvedBotId && this.pendingBotMainSession === resolvedBotId) {
      this.pendingSubmission = { text, files, skills, referencedSessions, images, delivery: requestedDelivery };
      this.setOptimisticSend(null, text, files, skills, true);
      this.clearDraft();
      this.globalError.set("");
      return;
    }
    const global = this.heroGlobal();
    const useBotPrivateWorkspace = inBotMode && Boolean(resolvedBotId) && !this.heroCwd();
    const remoteDeviceId = (global || useBotPrivateWorkspace)
      ? null
      : (this.heroCwd() ? this.heroRemoteDeviceId() : this.remoteDeviceId());
    const useWorktree = !global && !remoteDeviceId && this.workMode() === "project" && this.heroWorktree();
    if (this.command({
      NewSession: {
        cwd: (global || useBotPrivateWorkspace) ? "" : (this.heroCwd() ?? this.cwd()),
        provider_id: configuration.providerId,
        model_id: configuration.modelId,
        reasoning_level: configuration.reasoningLevel,
        permissions: configuration.permissions,
        plan_enabled: configuration.planEnabled,
        bot_id: resolvedBotId,
        global,
        ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
        ...(useWorktree ? { worktree: true } : {}),
      },
    })) {
      this.pendingNewSessions.push({ botId: resolvedBotId });
      this.heroWorktree.set(false);
      this.pendingSubmission = { text, files, skills, referencedSessions, images, delivery: requestedDelivery };
      this.setOptimisticSend(null, text, files, skills, true);
      this.clearDraft();
      this.globalError.set("");
    }
  }

  currentItems(): ChatItem[] {
    const id = this.current();
    const base = id ? (this.items()[id] ?? []) : [];
    const opt = this.optimisticUser();
    if (!opt) return base;
    const matchesCurrent = id === null ? opt.sessionId === null : opt.sessionId === id;
    if (!matchesCurrent) return base;
    if (base.some((item) => item.id === opt.tempId)) return base;
    return [...base, opt.item];
  }

  hasOptimisticSendForCurrent(): boolean {
    const opt = this.optimisticUser();
    if (!opt) return false;
    const id = this.current();
    return id === null ? opt.sessionId === null : opt.sessionId === id;
  }

  consumeBubbleLaunch(itemId: string): { fromHero: boolean } | null {
    const entry = this.bubbleLaunches.get(itemId);
    if (!entry) return null;
    this.bubbleLaunches.delete(itemId);
    if (Date.now() - entry.atMs > 2000) return null;
    return { fromHero: entry.fromHero };
  }

  stableRowKey(rowId: string): string {
    return this.rowKeyAliases.get(rowId) ?? rowId;
  }

  private setOptimisticSend(
    sessionId: string | null,
    text: string,
    files: string[],
    skills: string[],
    fromHero: boolean,
  ): void {
    const tempId = fromHero ? "user-1" : `optimistic-user-${++generatedId}`;
    const now = Date.now();
    this.bubbleLaunches.set(tempId, { fromHero, atMs: now });
    this.optimisticUser.set({
      tempId,
      sessionId,
      fromHero,
      item: {
        kind: "user",
        id: tempId,
        text,
        files: [...files],
        skills: [...skills],
        imageNums: [],
        sentAtMs: now,
      },
    });
  }

  clearDraft(): void {
    this.draft.set("");
    this.draftFiles.set([]);
    this.draftSkills.set([]);
    this.draftSessions.set([]);
    this.draftExpertBotId.set(null);
    this.draftImages.set([]);
    this.fileSearchResults.set({ query: "", results: [] });
  }

  sendExtensionMessage(raw: string): boolean {
    const content = raw.trim();
    const sessionId = this.current();
    if (!content || !sessionId) return false;
    if (this.questions()[sessionId] || (this.approvals()[sessionId] ?? []).length > 0) {
      return false;
    }
    if (this.projectTrustRequired()) {
      this.requestProjectTrust();
      return false;
    }
    const configuration = this.configuration();
    return this.command({
      SendMessage: {
        session_id: sessionId,
        content,
        files: [],
        skills: [],
        images: [],
        permissions: configuration.permissions,
        delivery: "queue",
      },
    });
  }

  addDraftFile(path: string): void {
    const trimmed = path.trim();
    if (!trimmed) return;
    if (!this.draftFiles().includes(trimmed)) {
      this.draftFiles.update((files) => [...files, trimmed]);
    }
    const mention = `@${trimmed}`;
    const current = this.draft();
    if (!current.includes(mention)) {
      const prefix = current.length > 0 && !/\s$/.test(current) ? `${current} ` : current;
      this.draft.set(`${prefix}${mention} `);
    }
  }

  removeDraftFile(path: string): void {
    this.draftFiles.update((files) => files.filter((file) => file !== path));
  }

  addDraftImages(images: ComposerImage[]): void {
    this.draftImages.update((current) => [...current, ...images].slice(0, 8));
  }

  removeDraftImage(id: string): void {
    const images = this.draftImages();
    const index = images.findIndex((image) => image.id === id);
    if (index < 0) return;
    this.draftImages.set(images.filter((image) => image.id !== id));
    this.draft.update((text) => updateImageMentionsAfterRemoval(text, index + 1, images.length));
  }

  searchFiles(
    query: string,
    overrideCwd?: string | null,
    overrideRemoteDeviceId?: string | null,
  ): void {
    const explicitCwd = overrideCwd?.trim();
    if (explicitCwd) {
      this.command({
        SearchFiles: {
          session_id: "",
          query,
          cwd: explicitCwd,
          ...(overrideRemoteDeviceId ? { remote_device_id: overrideRemoteDeviceId } : {}),
        },
      });
      return;
    }
    const sessionId = this.current();
    const remoteDeviceId = sessionId ? this.remoteDeviceId() : (this.heroCwd() ? this.heroRemoteDeviceId() : this.remoteDeviceId());
    this.command({
      SearchFiles: {
        session_id: sessionId ?? "",
        query,
        cwd: sessionId ? null : (this.heroCwd() ?? this.cwd()),
        ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
      },
    });
  }

  async searchSessionContent(query: string): Promise<SessionContentHit[]> {
    return (await this.agent.searchSessionContent(query)) as SessionContentHit[];
  }

  async searchTeamMessages(query: string, limit = 25): Promise<TeamMessageSearchHit[]> {
    return (await this.agent.searchTeamMessages(query, limit)) as TeamMessageSearchHit[];
  }

  async fetchUsageReport(params: UsageReportQueryParams = {}): Promise<UsageReport | null> {
    if (!this.started && !this.agent.hasLiveSocket()) {
      return this.usageReport();
    }
    this.usageLoading.set(true);
    this.usageError.set("");
    try {
      const now = new Date();
      const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
      const dayMs = 86_400_000;
      const report = (await this.agent.usageReport({
        ...(params.provider ? { provider: params.provider } : {}),
        ...(params.model ? { model: params.model } : {}),
        ...(params.workspace ? { workspace: params.workspace } : {}),
        range_start_ms: params.range_start_ms ?? 0,
        today_start_ms: params.today_start_ms ?? startOfToday,
        last_7_days_start_ms: params.last_7_days_start_ms ?? Math.max(0, startOfToday - 6 * dayMs),
        last_30_days_start_ms: params.last_30_days_start_ms ?? Math.max(0, startOfToday - 29 * dayMs),
        refresh_pricing: params.refresh_pricing ?? false,
      })) as UsageReport;
      this.usageReport.set(report);
      return report;
    } catch (error) {
      this.usageError.set(error instanceof Error ? error.message : String(error));
      return null;
    } finally {
      this.usageLoading.set(false);
    }
  }

  async queryUsageRequestLog(params: UsageRequestLogQueryParams = {}): Promise<UsageRequestLogPage> {
    return (await this.agent.usageRequestLog({
      ...(params.provider ? { provider: params.provider } : {}),
      ...(params.model ? { model: params.model } : {}),
      ...(params.workspace ? { workspace: params.workspace } : {}),
      ...(params.session_id ? { session_id: params.session_id } : {}),
      ...(params.source ? { source: params.source } : {}),
      ...(params.status ? { status: params.status } : {}),
      ...(params.search?.trim() ? { search: params.search.trim() } : {}),
      range_start_ms: params.range_start_ms ?? 0,
      page: params.page ?? 0,
      page_size: params.page_size ?? 20,
    })) as UsageRequestLogPage;
  }

  async fetchUsageRequestLog(params: UsageRequestLogQueryParams = {}): Promise<UsageRequestLogPage | null> {
    this.usageLogLoading.set(true);
    try {
      const page = await this.queryUsageRequestLog(params);
      this.usageRequestLog.set(page);
      return page;
    } catch (error) {
      this.usageError.set(error instanceof Error ? error.message : String(error));
      return null;
    } finally {
      this.usageLogLoading.set(false);
    }
  }

  async refreshProviderQuotas(providerId?: string): Promise<boolean> {
    const installed = this.pluginPackages().some(
      (pkg) => pkg.id === "com.pigcode.ext.provider-quotas" && pkg.enabled,
    );
    if (!installed) return false;
    this.quotasRefreshing.set(true);
    try {
      await this.invokePluginUi("com.pigcode.ext.provider-quotas", "refreshQuotas", {
        providerId: providerId ?? null,
        force: true,
      });
      return true;
    } catch (error) {
      this.usageError.set(error instanceof Error ? error.message : String(error));
      return false;
    } finally {
      this.quotasRefreshing.set(false);
    }
  }

  stop(): void {
    const sessionId = this.current();
    if (!sessionId) return;
    if (this.expertStreams()[sessionId]?.running) {
      void this.cancelProjectExpert(sessionId);
    }
    if (this.running()[sessionId]) {
      this.command({ Interrupt: { session_id: sessionId } }, sessionId);
    }
  }

  sendWithOppositeDelivery(): void {
    this.send(oppositeDelivery(this.config()?.default_delivery ?? "queue"));
  }

  clearContext(): void {
    const sessionId = this.current();
    if (!sessionId) {
      this.clearDraft();
      return;
    }
    if (this.running()) {
      this.globalError.set(t("store.error.stop_turn_first"));
      return;
    }
    if (this.command({ ClearContext: { session_id: sessionId } }, sessionId)) {
      this.clearDraft();
    }
  }

  clearTranscript(): void {
    const sessionId = this.current();
    if (!sessionId) {
      this.newTask();
      this.clearDraft();
      return;
    }
    this.items.update((all) => ({ ...all, [sessionId]: [] }));
    this.turns.update((all) => ({ ...all, [sessionId]: [] }));
    this.sessionChanges.update((all) => ({ ...all, [sessionId]: {} }));
    this.activeTurns.delete(sessionId);
    this.errors.update((all) => ({ ...all, [sessionId]: "" }));
  }

  answerApproval(decision: ApprovalDecision, feedback?: string): void {
    const sessionId = this.current();
    if (!sessionId) return;
    this.answerApprovalForSession(sessionId, decision, feedback);
  }

  answerApprovalForSession(
    sessionId: string,
    decision: ApprovalDecision,
    feedback?: string,
    requestId?: string,
  ): void {
    const list = this.approvals()[sessionId] ?? [];
    const approval = requestId
      ? list.find((item) => item.requestId === requestId)
      : list[0];
    if (!approval) return;
    if (this.command({
      ApprovalReply: { request_id: approval.requestId, decision, feedback: feedback ?? null },
    }, sessionId)) {
      this.approvals.update((all) => ({
        ...all,
        [sessionId]: (all[sessionId] ?? []).filter((item) => item.requestId !== approval.requestId),
      }));
      const remaining = (this.approvals()[sessionId] ?? []).length;
      if (remaining === 0) {
        this.updateItems(sessionId, (items) => items.map((item) =>
          item.kind === "tool" && item.approvalPending ? { ...item, approvalPending: false } : item
        ));
      }
    }
  }

  answerQuestion(answers: string[][] | null): void {
    const sessionId = this.current();
    if (!sessionId) return;
    this.answerQuestionForSession(sessionId, answers);
  }

  answerQuestionForSession(sessionId: string, answers: string[][] | null): void {
    const question = this.questions()[sessionId];
    if (!question) return;
    if (this.command({ QuestionReply: { request_id: question.requestId, answers } }, sessionId)) {
      this.questions.update((all) => ({ ...all, [sessionId]: null }));
    }
  }

  cancelQueued(id: string): void {
    this.queueCommand("CancelQueued", { id });
  }

  moveQueuedLane(id: string, steer: boolean): void {
    this.queueCommand("MoveQueuedLane", { id, steer });
  }

  reorderQueued(id: string, direction: -1 | 1): void {
    this.reorderQueuedBy(id, direction);
  }

  reorderQueuedBy(id: string, offset: number): void {
    const queue = this.currentQueue();
    const lane = queue.steer.some((item) => item.id === id) ? queue.steer : queue.pending;
    const index = lane.findIndex((item) => item.id === id);
    if (index < 0 || offset === 0) return;
    const target = Math.max(0, Math.min(lane.length - 1, index + offset));
    if (target === index) return;
    const beforeId = target < index ? lane[target]?.id ?? null : lane[target + 1]?.id ?? null;
    this.queueCommand("ReorderQueued", { id, before_id: beforeId });
  }

  sendQueuedNow(id: string): void {
    this.queueCommand("SendQueuedNow", { id });
  }

  editQueued(item: QueueItem): void {
    if (this.queueCommand("CancelQueued", { id: item.id })) {
      this.draft.set(item.text);
      this.draftSkills.set([...(item.skills ?? [])]);
      this.draftImages.set((item.images ?? []).map(composerImage));
    }
  }

  reorderQueuedBefore(id: string, beforeId: string | null): void {
    this.queueCommand("ReorderQueued", { id, before_id: beforeId });
  }

  resumeQueue(): void {
    this.queueCommand("ResumeQueue", {});
  }

  resolveHeld(disposition: HeldDisposition): void {
    this.queueCommand("ResolveHeldQueue", { disposition });
  }

  private queueCommand(kind: string, data: Payload): boolean {
    const sessionId = this.current();
    return sessionId ? this.command({ [kind]: { session_id: sessionId, ...data } }, sessionId) : false;
  }

  currentTurns(): TurnState[] {
    const id = this.current();
    return id ? (this.turns()[id] ?? []) : [];
  }

  currentTodos(): TodoItem[] {
    const id = this.current();
    return id ? (this.todos()[id] ?? []) : [];
  }

  currentJobs(): JobSummary[] {
    const id = this.current();
    return id ? (this.jobs()[id] ?? []) : [];
  }

  currentChanges(): EditDiff[] {
    const id = this.current();
    return id ? Object.values(this.sessionChanges()[id] ?? {}) : [];
  }

  currentUsage(): ContextUsage | undefined {
    const id = this.current();
    return id ? this.contextUsage()[id] : undefined;
  }

  currentBreakdown(): ContextBreakdown | undefined {
    const id = this.current();
    return id ? this.contextBreakdowns()[id] : undefined;
  }

  sessionTotals(): {
    turns: number;
    steps: number;
    output: number;
    decodeMs: number;
    apiMs: number;
    toolMs: number;
    toolExecMs: number;
    toolWallMs: number;
    userWaitMs: number;
    compactMs: number;
    hookMs: number;
    reviewMs: number;
    overheadMs: number;
    ttftMs: number;
    ttftSteps: number;
  } {
    const totals = {
      turns: 0, steps: 0, output: 0, decodeMs: 0, apiMs: 0, toolMs: 0,
      toolExecMs: 0, toolWallMs: 0, userWaitMs: 0, compactMs: 0,
      hookMs: 0, reviewMs: 0, overheadMs: 0, ttftMs: 0, ttftSteps: 0,
    };
    for (const turn of this.currentTurns()) {
      if (turn.status === "running" || ((turn.durationMs ?? 0) === 0 && !turn.stats)) continue;
      totals.turns += 1;
      const stats = turn.stats;
      if (!stats) continue;
      totals.steps += stats.api_steps;
      totals.apiMs += stats.api_ms;
      totals.toolMs += stats.tool_ms;
      totals.toolExecMs += stats.tool_exec_ms ?? 0;
      totals.toolWallMs += stats.tool_wall_ms ?? 0;
      totals.userWaitMs += stats.user_wait_ms ?? 0;
      totals.compactMs += stats.compact_ms ?? 0;
      totals.hookMs += stats.hook_ms ?? 0;
      totals.reviewMs += stats.review_ms ?? 0;
      totals.overheadMs += stats.overhead_ms ?? 0;
      totals.ttftMs += stats.ttft_ms;
      totals.ttftSteps += stats.ttft_steps;
      const decodeMs = stats.api_ms - stats.ttft_ms;
      if (stats.ttft_ms > 0 && decodeMs > 0) {
        totals.output += stats.output;
        totals.decodeMs += decodeMs;
      }
    }
    return totals;
  }

  isExpanded(id: string): boolean {
    return this.expandedItems()[id] ?? false;
  }

  toggleExpanded(id: string): void {
    this.expandedItems.update((all) => ({ ...all, [id]: !this.isExpanded(id) }));
  }

  isTurnExpanded(id: string): boolean {
    return this.expandedTurns()[id] ?? false;
  }

  toggleTurnExpanded(id: string): void {
    this.expandedTurns.update((all) => ({ ...all, [id]: !this.isTurnExpanded(id) }));
  }

  markCopied(id: string): void {
    this.copiedItems.update((all) => ({ ...all, [id]: true }));
    setTimeout(() => this.copiedItems.update((all) => ({ ...all, [id]: false })), 1200);
  }

  openChanges(): void {
    this.refreshGitStatus();
    this.rightPanelRequest.set({ kind: "changes", key: `changes-${Date.now()}` });
  }

  openContext(): void {
    void this.refreshWorkspaceContext();
    this.rightPanelRequest.set({ kind: "context", key: `context-${Date.now()}` });
  }

  openWorkspaceFiles(cwd?: string, remoteDeviceId?: string | null): void {
    const target = cwd?.trim() || this.cwd();
    const remote = remoteDeviceId !== undefined
      ? remoteDeviceId
      : (cwd ? null : this.remoteDeviceId());
    if (target === this.cwd() && (remote ?? null) === (this.remoteDeviceId() ?? null)) {
      this.refreshGitStatus();
    }
    this.rightPanelRequest.set({
      kind: "files",
      key: `files-${target}-${remote ?? "local"}-${Date.now()}`,
      cwd: target,
      remoteDeviceId: remote ?? null,
    });
  }

  openSettingsTarget(target: string): void {
    this.pluginNavigation.set(target);
  }

  openFile(path: string, line?: number): void {
    this.rightPanelRequest.set({
      kind: "file",
      key: `file-${path}-${line ?? 0}-${Date.now()}`,
      path,
      cwd: this.cwd(),
      remoteDeviceId: this.remoteDeviceId(),
      line,
    });
  }

  openCompactSummary(text: string): void {
    this.rightPanelRequest.set({ kind: "compact", key: `compact-${Date.now()}`, text });
  }

  openSubagent(agentId: string): void {
    const sessionId = this.current();
    if (!sessionId) return;
    this.command({ LoadSubagent: { session_id: sessionId, agent_id: agentId } }, sessionId);
    this.rightPanelRequest.set({ kind: "subagent", key: `agent-${agentId}-${Date.now()}`, sessionId, agentId });
  }

  openJob(job: JobSummary): void {
    this.rightPanelRequest.set({ kind: "task", key: `job-${job.id}-${Date.now()}`, task: job });
  }

  readFile(
    path: string,
    cwd: string,
    remoteDeviceId?: string | null,
  ): Promise<{ content: string; truncated: boolean }> {
    return this.agent.readFile(path, cwd, remoteDeviceId ?? this.remoteDeviceId());
  }

  listDirectory(
    path?: string | null,
    remoteDeviceId?: string | null,
    includeFiles = false,
  ): Promise<DirectoryListing> {
    return this.agent.listDirectory(path, includeFiles, remoteDeviceId ?? null);
  }

  sessionImageSource(sessionId: string, imageNumber: number): string {
    const key = `${sessionId}:${imageNumber}`;
    const cached = this.imageSources()[key];
    if (cached !== undefined) return cached;
    if (!this.imageSourcesPending.has(key)) {
      this.imageSourcesPending.add(key);
      const loader = this.agent.currentTarget.kind === "local"
        ? this.agent.sessionImageSource(sessionId, imageNumber)
        : this.agent.sessionImage(sessionId, imageNumber).then((img) => imageDataUrl(img.bytes, img.mime));
      void loader.then((source) => {
        this.imageSources.update((all) => {
          const next = { ...all, [key]: source };
          const keys = Object.keys(next);
          // Bound remote data-URL cache in memory (especially on mobile).
          if (this.agent.currentTarget.kind !== "local" && keys.length > 30) {
            for (const oldest of keys.slice(0, keys.length - 30)) {
              delete next[oldest];
              this.imageSourcesPending.delete(oldest);
            }
          }
          return next;
        });
      }, () => {
        this.imageSourcesPending.delete(key);
        this.imageSources.update((all) => ({ ...all, [key]: "" }));
      });
    }
    return "";
  }

  sessionImageStatus(sessionId: string, imageNumber: number): SessionImageStatus {
    const key = `${sessionId}:${imageNumber}`;
    const cached = this.imageSources()[key];
    if (cached === undefined) {
      this.sessionImageSource(sessionId, imageNumber);
      return "loading";
    }
    return cached.length > 0 ? "loaded" : "error";
  }

  retrySessionImage(sessionId: string, imageNumber: number): void {
    const key = `${sessionId}:${imageNumber}`;
    this.imageSourcesPending.delete(key);
    this.imageSources.update((all) => {
      if (!(key in all)) return all;
      const next = { ...all };
      delete next[key];
      return next;
    });
    this.sessionImageSource(sessionId, imageNumber);
  }

  forkTurn(turnId: string): void {
    const sessionId = this.current();
    if (!sessionId) return;
    const index = this.currentTurns().findIndex((turn) => turn.id === turnId);
    if (index >= 0) this.command({ ForkSession: { session_id: sessionId, turns: index + 1 } }, sessionId);
  }

  recallLastMessage(): void {
    const sessionId = this.current();
    if (!sessionId || this.running()[sessionId]) return;
    const items = this.items()[sessionId] ?? [];
    const user = items.findLast((item) => item.kind === "user");
    if (!user || user.kind !== "user") return;
    this.rewindToUserMessage(user.id);
  }

  rewindTurnsCountForUserItem(itemId: string): number {
    const sessionId = this.current();
    if (!sessionId) return 0;
    const users = (this.items()[sessionId] ?? []).filter((item) => item.kind === "user");
    const index = users.findIndex((item) => item.id === itemId);
    if (index < 0) return 0;
    return users.length - index;
  }

  rewindToUserMessage(itemId: string): void {
    const sessionId = this.current();
    if (!sessionId || this.running()[sessionId]) return;
    const users = (this.items()[sessionId] ?? []).filter((item) => item.kind === "user");
    const index = users.findIndex((item) => item.id === itemId);
    if (index < 0) return;
    const user = users[index];
    if (user.kind !== "user") return;
    const turns = users.length - index;
    this.draft.set(user.text);
    this.draftFiles.set(user.files);
    this.draftSkills.set([...(user.skills ?? [])]);
    if (user.imageNums.length > 0) {
      void Promise.all(
        user.imageNums.map(async (imageNumber): Promise<ComposerImage | null> => {
          try {
            const [image, preview] = await Promise.all([
              this.agent.sessionImage(sessionId, imageNumber),
              this.agent.sessionImageSource(sessionId, imageNumber),
            ]);
            return {
              ...image,
              id: `recalled-${imageNumber}`,
              preview,
            };
          } catch {
            return null;
          }
        }),
      ).then((loaded) => {
        this.draftImages.set(loaded.filter((item): item is ComposerImage => item !== null));
      });
    } else {
      this.draftImages.set([]);
    }
    if (turns === 1) {
      this.command({ RecallLastMessage: { session_id: sessionId } }, sessionId);
    } else {
      this.command({ RewindConversation: { session_id: sessionId, turns } }, sessionId);
    }
  }

  retryNow(): void {
    const sessionId = this.current();
    if (!sessionId) return;
    this.retrying.update((all) => {
      const current = all[sessionId];
      if (!current) return all;
      return { ...all, [sessionId]: { ...current, retrying_now: true } };
    });
    this.command({ RetryNow: { session_id: sessionId } }, sessionId);
  }

  trustWorkspace(path: string): void {
    this.command({ TrustWorkspace: { workspace: path } });
  }

  isWorkspaceTrusted(path: string): boolean {
    const config = this.config();
    if (!config) return false;
    const key = normalizeWorkspacePathKey(path, null);
    if (!key) return false;
    return (config.security?.trusted_projects ?? []).some((entry) =>
      normalizeWorkspacePathKey(entry, null) === key
    );
  }

  private isManagedBotWorkspace(path: string): boolean {
    const normalized = path.replace(/[\\/]+$/, "");
    return /[\\/]workspaces[\\/](bots[\\/][^\\/]+|shared)$/i.test(normalized);
  }

  projectTrustTargetPath(): string | null {
    const session = this.sessions().find((item) => item.id === this.current());
    if (session) {
      if (session.global || session.remote_device_id) return null;
      const path = sessionWorkspacePath(session);
      if (!path || path === ".") return null;
      if (session.bot_id && this.isManagedBotWorkspace(path)) return null;
      return path;
    }
    if (this.heroGlobal()) return null;
    const remoteDeviceId = this.heroRemoteDeviceId() ?? this.remoteDeviceId();
    if (remoteDeviceId) return null;
    if (this.workMode() === "bot" || this.heroBotId()) {
      const heroPath = this.heroCwd();
      if (!heroPath || heroPath === "." || this.isManagedBotWorkspace(heroPath)) return null;
      return this.displayWorkspacePath(heroPath, null);
    }
    const path = this.activeWorkspacePath() || this.cwd();
    if (!path || path === ".") return null;
    return path;
  }

  private projectTrustRequired(): boolean {
    if (!this.config()) return false;
    const path = this.projectTrustTargetPath();
    if (!path) return false;
    return !this.isWorkspaceTrusted(path);
  }

  private requestProjectTrust(): void {
    const path = this.projectTrustTargetPath();
    if (!path) return;
    const key = this.current() ?? `workspace:${path}`;
    this.projectHooks.update((all) => ({
      ...all,
      [key]: { path, count: 0 },
    }));
  }

  trustProjectHooks(sessionId = this.current()): void {
    if (sessionId) this.command({ TrustProjectHooks: { session_id: sessionId } }, sessionId);
  }

  dismissProjectHooks(sessionId = this.current()): void {
    if (sessionId) this.projectHooks.update((all) => ({ ...all, [sessionId]: null }));
  }

  dismissProjectHooksForPath(path: string): void {
    const targetKey = normalizeWorkspacePathKey(path, null);
    if (!targetKey) return;
    this.projectHooks.update((all) => {
      let changed = false;
      const next = { ...all };
      for (const [key, notice] of Object.entries(all)) {
        if (notice && normalizeWorkspacePathKey(notice.path, null) === targetKey) {
          next[key] = null;
          changed = true;
        }
      }
      return changed ? next : all;
    });
  }

  private clearTrustedProjectHooks(): void {
    this.projectHooks.update((all) => {
      let changed = false;
      const next = { ...all };
      for (const [key, notice] of Object.entries(all)) {
        if (notice && this.isWorkspaceTrusted(notice.path)) {
          next[key] = null;
          changed = true;
        }
      }
      return changed ? next : all;
    });
  }

  private command(op: Payload, sessionId?: string): boolean {
    try {
      this.agent.send(JSON.stringify(op));
      this.globalError.set("");
      return true;
    } catch (error) {
      const message = errorMessage(error);
      if (sessionId) this.setError(sessionId, message);
      else this.globalError.set(message);
      return false;
    }
  }

  private updateConfiguration(changes: Partial<SessionConfiguration>): void {
    const sessionId = this.current();
    if (!sessionId) {
      this.heroConfiguration.update((configuration) => ({ ...configuration, ...changes }));
      return;
    }
    this.configurations.update((all) => ({
      ...all,
      [sessionId]: { ...(all[sessionId] ?? this.heroConfiguration()), ...changes },
    }));
  }

  private syncCurrentModelName(fallback = ""): void {
    const selected = this.selectedModel();
    this.currentModel.set(selected?.model.name || selected?.model.id || fallback);
  }

  saveThemePreference(theme: string, mode: "system" | "light" | "dark"): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, theme, theme_mode: mode });
  }

  heroEffect(): HeroEffectId {
    const raw = this.config()?.hero_effect;
    switch (raw) {
      case "chrome":
      case "aurora":
      case "glass":
      case "matrix":
      case "nebula":
        return raw;
      default:
        return "chrome";
    }
  }

  saveHeroEffect(effect: HeroEffectId): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, hero_effect: effect });
  }

  saveLanguage(language: "system" | "zh-CN" | "en"): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, language: language === "system" ? null : language });
  }

  saveDeveloperOptions(options: Partial<DeveloperConfig>): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, developer: { ...config.developer, ...options } });
  }

  saveSandboxOptions(options: Partial<SandboxConfig>): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, sandbox: { ...config.sandbox, ...options } });
  }

  saveBrowserOptions(options: Partial<BrowserConfig>): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, browser: { ...config.browser, ...options } });
  }

  saveDesktopOptions(options: Partial<DesktopConfig>): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, desktop: { ...config.desktop, ...options } });
  }

  saveLspOptions(options: Partial<LspConfig>): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, lsp: { ...config.lsp, ...options } });
  }

  saveHistorySearchOptions(options: Partial<HistorySearchConfig>): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, history_search: { ...config.history_search, ...options } });
  }

  saveLspServer(id: string, server: LspServerConfig | null): void {
    const config = this.config();
    if (!config) return;
    const nextServers = { ...(config.lsp?.servers ?? {}) };
    if (server === null) {
      delete nextServers[id];
    } else {
      nextServers[id] = server;
    }
    this.saveConfig({
      ...config,
      lsp: {
        ...config.lsp,
        servers: nextServers,
      },
    });
  }

  saveCodeMode(code_mode: CodeMode): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, code_mode });
  }

  saveSecurityOptions(options: Partial<SecurityConfig>): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, security: { ...config.security, ...options } });
  }

  removeTrustedProject(path: string): void {
    const config = this.config();
    if (!config) return;
    const current = config.security?.trusted_projects ?? [];
    const next = current.filter((item) => item !== path);
    this.saveSecurityOptions({ trusted_projects: next });
  }

  saveHooksOptions(options: Partial<HooksConfig>): void {
    const config = this.config();
    if (config) this.saveConfig({ ...config, hooks: { ...config.hooks, ...options } });
  }

  async refreshProviderPresets(force = false): Promise<void> {
    if (!this.started && !this.agent.hasLiveSocket()) {
      return;
    }
    if (this.providerPresetsLoading()) return;
    this.providerPresetsLoading.set(true);
    if (force) this.providerPresetsError.set("");
    try {
      const response = await this.agent.providerPresetsList(force);
      if (Array.isArray(response?.presets) && response.presets.length > 0) {
        this.remoteProviderPresets.set(response.presets);
      }
      if (force && response?.error) {
        this.providerPresetsError.set(response.error);
      } else {
        this.providerPresetsError.set("");
      }
    } catch (error) {
      if (force) {
        this.providerPresetsError.set(errorMessage(error));
      }
    } finally {
      this.providerPresetsLoading.set(false);
    }
  }

  async refreshPermissions(cwd?: string | null): Promise<PermissionsStateSnapshot | null> {
    if (!this.started && !this.agent.hasLiveSocket()) {
      return this.permissionsState();
    }
    this.permissionsLoading.set(true);
    this.permissionsError.set("");
    try {
      const targetCwd = cwd ?? this.activeWorkspacePath() ?? this.cwd();
      const state = (await this.agent.permissionsRead(targetCwd)) as PermissionsStateSnapshot;
      this.permissionsState.set(state);
      return state;
    } catch (error) {
      this.permissionsError.set(errorMessage(error));
      return null;
    } finally {
      this.permissionsLoading.set(false);
    }
  }

  async saveUserPermissions(allow: string[], deny: string[]): Promise<PermissionFileSnapshot | null> {
    this.permissionsError.set("");
    try {
      const saved = (await this.agent.permissionsSave(allow, deny)) as PermissionFileSnapshot;
      this.permissionsState.update((current) =>
        current
          ? { ...current, user: saved }
          : { user: saved, project: null, project_trusted: false },
      );
      return saved;
    } catch (error) {
      this.permissionsError.set(errorMessage(error));
      return null;
    }
  }

  async refreshSubagents(cwd?: string | null): Promise<SubagentsSnapshot | null> {
    if (!this.started && !this.agent.hasLiveSocket()) {
      return this.subagentsSnapshot();
    }
    this.subagentsLoading.set(true);
    this.subagentsError.set("");
    try {
      const targetCwd = cwd ?? this.activeWorkspacePath() ?? this.cwd();
      const snapshot = (await this.agent.agentsList(targetCwd)) as SubagentsSnapshot;
      this.subagentsSnapshot.set(snapshot);
      return snapshot;
    } catch (error) {
      this.subagentsError.set(errorMessage(error));
      return null;
    } finally {
      this.subagentsLoading.set(false);
    }
  }

  async saveSubagent(
    input: SubagentSaveInput,
    cwd?: string | null,
  ): Promise<SubagentsSnapshot | null> {
    this.subagentsError.set("");
    try {
      const targetCwd = cwd ?? this.activeWorkspacePath() ?? this.cwd();
      const snapshot = (await this.agent.agentsSave(
        input as unknown as Record<string, unknown>,
        targetCwd,
      )) as SubagentsSnapshot;
      this.subagentsSnapshot.set(snapshot);
      return snapshot;
    } catch (error) {
      this.subagentsError.set(errorMessage(error));
      return null;
    }
  }

  async deleteSubagent(
    scope: "user" | "project",
    name: string,
    cwd?: string | null,
  ): Promise<SubagentsSnapshot | null> {
    this.subagentsError.set("");
    try {
      const targetCwd = cwd ?? this.activeWorkspacePath() ?? this.cwd();
      const snapshot = (await this.agent.agentsDelete(
        scope,
        name,
        targetCwd,
      )) as SubagentsSnapshot;
      this.subagentsSnapshot.set(snapshot);
      return snapshot;
    } catch (error) {
      this.subagentsError.set(errorMessage(error));
      return null;
    }
  }

  async setSubagentModelOverride(
    name: string,
    model: string | null,
    thoughtLevel: string | null,
    cwd?: string | null,
  ): Promise<SubagentsSnapshot | null> {
    this.subagentsError.set("");
    try {
      const targetCwd = cwd ?? this.activeWorkspacePath() ?? this.cwd();
      const snapshot = (await this.agent.agentsSetOverride(
        name,
        model,
        thoughtLevel,
        targetCwd,
      )) as SubagentsSnapshot;
      this.subagentsSnapshot.set(snapshot);
      return snapshot;
    } catch (error) {
      this.subagentsError.set(errorMessage(error));
      return null;
    }
  }

  async refreshMcpServers(cwd?: string | null): Promise<void> {
    this.mcpLoading.set(true);
    this.mcpError.set("");
    try {
      const targetCwd = cwd ?? this.cwd();
      const servers = await this.agent.mcpList(targetCwd);
      this.mcpServers.set(servers);
    } catch (error) {
      this.mcpError.set(errorMessage(error));
    } finally {
      this.mcpLoading.set(false);
    }
  }

  async upsertMcpServer(input: McpServerUpsertInput): Promise<McpServerRecord | null> {
    this.mcpError.set("");
    try {
      const record = await this.agent.mcpUpsert(input);
      await this.refreshMcpServers();
      if (this.workspaceContext()) void this.refreshWorkspaceContext();
      return record;
    } catch (error) {
      this.mcpError.set(errorMessage(error));
      return null;
    }
  }

  async deleteMcpServer(name: string): Promise<boolean> {
    this.mcpError.set("");
    try {
      const removed = await this.agent.mcpDelete(name);
      await this.refreshMcpServers();
      if (this.workspaceContext()) void this.refreshWorkspaceContext();
      return removed;
    } catch (error) {
      this.mcpError.set(errorMessage(error));
      return false;
    }
  }

  async setMcpServerDisabled(name: string, disabled: boolean): Promise<boolean> {
    this.mcpError.set("");
    try {
      await this.agent.mcpSetDisabled(name, disabled);
      await this.refreshMcpServers();
      if (this.workspaceContext()) void this.refreshWorkspaceContext();
      return true;
    } catch (error) {
      this.mcpError.set(errorMessage(error));
      return false;
    }
  }

  async refreshWorkspaceContext(cwd?: string | null): Promise<void> {
    this.workspaceContextLoading.set(true);
    this.workspaceContextError.set("");
    try {
      const targetCwd = cwd ?? this.cwd();
      const info = await this.agent.workspaceContextInfo(targetCwd);
      this.workspaceContext.set(info);
      this.mcpServers.set(info.mcp_servers);
    } catch (error) {
      this.workspaceContextError.set(errorMessage(error));
    } finally {
      this.workspaceContextLoading.set(false);
    }
  }

  refreshSandboxStatus(): void {
    void this.agent.sandboxStatus().then((parsed) => {
      const status = parsed as Partial<PlatformSandboxStatus>;
      if (
        typeof status.enabled === "boolean" &&
        typeof status.supported === "boolean" &&
        typeof status.backend === "string"
      ) {
        const caps = status.capabilities;
        this.sandboxStatusState.set({
          enabled: status.enabled,
          supported: status.supported,
          backend: status.backend,
          detail: status.detail ?? null,
          enforcement: status.enforcement === "full" || status.enforcement === "partial"
            ? status.enforcement
            : null,
          capabilities: caps && typeof caps === "object"
            ? {
                write_confine: Boolean(caps.write_confine),
                read_deny: Boolean(caps.read_deny),
                network_block: Boolean(caps.network_block),
                domain_proxy: Boolean(caps.domain_proxy),
              }
            : {
                write_confine: false,
                read_deny: false,
                network_block: false,
                domain_proxy: false,
              },
          allow_degraded: Boolean(status.allow_degraded),
          full_supported: typeof status.full_supported === "boolean"
            ? status.full_supported
            : status.supported,
          degraded_available: Boolean(status.degraded_available),
          degraded_backend: typeof status.degraded_backend === "string"
            ? status.degraded_backend
            : null,
          degraded_detail: typeof status.degraded_detail === "string"
            ? status.degraded_detail
            : null,
        });
      }
    }, () => {
      // Ignore if daemon is not ready yet.
    });
  }

  sandboxStatus(): PlatformSandboxStatus | null {
    return this.sandboxStatusState();
  }

  currentSideQuestion(): SideQuestionSessionState | null {
    const sid = this.current();
    if (!sid) return null;
    return this.sideQuestions()[sid] ?? null;
  }

  openSideQuestion(quotedText?: string | null): void {
    const sid = this.current();
    if (!sid) {
      this.globalError.set(t("store.error.send_first"));
      return;
    }
    const cleaned = quotedText?.trim() || null;
    this.sideQuestions.update((all) => {
      const existing = all[sid];
      const sideId = existing?.sideId ?? `sq-${Date.now()}-${++this.sideSeq}`;
      return {
        ...all,
        [sid]: {
          sideId,
          open: true,
          draftQuote: cleaned !== null ? cleaned : (existing?.draftQuote ?? null),
          turns: existing?.turns ?? [],
          running: existing?.running ?? false,
        },
      };
    });
  }

  clearSideQuestionQuote(): void {
    const sid = this.current();
    if (!sid) return;
    this.sideQuestions.update((all) => {
      const existing = all[sid];
      if (!existing) return all;
      return { ...all, [sid]: { ...existing, draftQuote: null } };
    });
  }

  sendSideQuestion(question: string, quotedText?: string | null): boolean {
    const sid = this.current();
    const trimmed = question.trim();
    if (!sid || !trimmed) return false;
    const existing = this.sideQuestions()[sid];
    const sideId = existing?.sideId ?? `sq-${Date.now()}-${++this.sideSeq}`;
    const effectiveQuote = (quotedText !== undefined ? quotedText : existing?.draftQuote)?.trim() || null;
    this.sideQuestions.update((all) => ({
      ...all,
      [sid]: {
        sideId,
        open: true,
        draftQuote: null,
        turns: existing?.turns ?? [],
        running: true,
      },
    }));
    const sent = this.command(
      {
        SideQuestionSend: {
          session_id: sid,
          side_id: sideId,
          question: trimmed,
          ...(effectiveQuote ? { quoted_text: effectiveQuote } : {}),
        },
      },
      sid,
    );
    if (!sent) {
      this.sideQuestions.update((all) => {
        const cur = all[sid];
        return cur ? { ...all, [sid]: { ...cur, running: false } } : all;
      });
    }
    return sent;
  }

  interruptSideQuestion(): void {
    const sid = this.current();
    if (!sid) return;
    const existing = this.sideQuestions()[sid];
    if (!existing) return;
    this.command({ SideQuestionInterrupt: { session_id: sid, side_id: existing.sideId } }, sid);
  }

  closeSideQuestion(): void {
    const sid = this.current();
    if (!sid) return;
    const existing = this.sideQuestions()[sid];
    if (!existing) return;
    this.command({ SideQuestionClose: { session_id: sid, side_id: existing.sideId } }, sid);
    this.sideQuestions.update((all) => {
      const next = { ...all };
      delete next[sid];
      return next;
    });
  }

  quoteIntoComposer(selectedText: string): void {
    const trimmed = selectedText.trim();
    if (!trimmed) return;
    const blockquote = trimmed
      .split(/\r?\n/)
      .map((line) => `> ${line}`)
      .join("\n");
    const current = this.draft();
    const prefix = current.trim().length > 0 ? `${current.replace(/\s+$/, "")}\n\n` : "";
    this.draft.set(`${prefix}${blockquote}\n\n`);
  }

  refreshLspStatus(): void {
    this.lspStatusLoading.set(true);
    void this.agent.lspStatus().then((rows) => {
      if (Array.isArray(rows)) {
        this.lspStatusState.set(
          rows.filter((item): item is LspServerStatus =>
            Boolean(item && typeof item === "object" && typeof (item as LspServerStatus).id === "string"),
          ),
        );
      }
      this.lspStatusLoading.set(false);
    }, () => {
      this.lspStatusLoading.set(false);
    });
  }

  lspStatuses(): LspServerStatus[] {
    return this.lspStatusState();
  }

  async processSample(): Promise<ProcessSample> {
    try {
      return (await this.agent.processSample()) as ProcessSample;
    } catch {
      return {};
    }
  }

  saveConfig(config: AppConfig): boolean {
    const sent = this.command({ SaveConfig: { config } });
    if (sent) {
      this.pendingConfigSaves += 1;
      this.config.set(config);
      this.syncCurrentModelName(this.currentModel());
    }
    return sent;
  }

  upsertProvider(provider: ProviderConfig): boolean {
    const config = this.config();
    if (!config) return false;
    const exists = config.providers.some((item) => item.id === provider.id);
    return this.saveConfig({
      ...config,
      providers: exists
        ? config.providers.map((item) => item.id === provider.id ? provider : item)
        : [...config.providers, provider],
    });
  }

  deleteProvider(providerId: string): boolean {
    const config = this.config();
    if (!config) return false;
    const isDefault = config.default_provider === providerId;
    return this.saveConfig({
      ...config,
      default_provider: isDefault ? "" : config.default_provider,
      default_model: isDefault ? "" : config.default_model,
      providers: config.providers.filter((provider) => provider.id !== providerId),
    });
  }

  setProviderEnabled(providerId: string, enabled: boolean): boolean {
    const provider = this.config()?.providers.find((item) => item.id === providerId);
    return provider ? this.upsertProvider({ ...provider, enabled }) : false;
  }

  upsertModel(providerId: string, model: ProviderConfig["models"][number], originalId = model.id): boolean {
    const provider = this.config()?.providers.find((item) => item.id === providerId);
    if (!provider) return false;
    const exists = provider.models.some((item) => item.id === originalId);
    return this.upsertProvider({
      ...provider,
      models: exists
        ? provider.models.map((item) => item.id === originalId ? model : item)
        : [...provider.models, model],
    });
  }

  deleteModel(providerId: string, modelId: string): boolean {
    const config = this.config();
    const provider = config?.providers.find((item) => item.id === providerId);
    if (!config || !provider) return false;
    return this.saveConfig({
      ...config,
      default_model: config.default_provider === providerId && config.default_model === modelId
        ? ""
        : config.default_model,
      providers: config.providers.map((item) => item.id === providerId
        ? { ...item, models: item.models.filter((model) => model.id !== modelId) }
        : item),
    });
  }

  setModelEnabled(providerId: string, modelId: string, enabled: boolean): boolean {
    const model = this.config()?.providers.find((provider) => provider.id === providerId)
      ?.models.find((item) => item.id === modelId);
    return model ? this.upsertModel(providerId, { ...model, enabled }) : false;
  }

  setProviderIcon(providerId: string, icon: string | null): boolean {
    const provider = this.config()?.providers.find((item) => item.id === providerId);
    return provider ? this.upsertProvider({ ...provider, icon }) : false;
  }

  setModelIcon(providerId: string, modelId: string, icon: string | null): boolean {
    const model = this.config()?.providers.find((provider) => provider.id === providerId)
      ?.models.find((item) => item.id === modelId);
    return model ? this.upsertModel(providerId, { ...model, icon }) : false;
  }

  setDefaultModel(providerId: string, modelId: string): boolean {
    const config = this.config();
    return config ? this.saveConfig({ ...config, default_provider: providerId, default_model: modelId }) : false;
  }

  testProvider(providerId: string): boolean {
    if (this.testingProviders()[providerId]) return false;
    const sent = this.command({ TestProvider: { provider_id: providerId } });
    if (sent) this.testingProviders.update((all) => ({ ...all, [providerId]: true }));
    return sent;
  }

  lookupModel(id: string): boolean {
    return this.command({ ModelLookup: { id } });
  }

  setProviderApiKey(providerId: string, secret: string): boolean {
    return this.command({ SetProviderApiKey: { provider_id: providerId, secret } });
  }

  clearProviderApiKey(providerId: string): boolean {
    return this.command({ ClearProviderApiKey: { provider_id: providerId } });
  }

  syncPlugins(): void {
    void this.agent.syncPlugins().catch((error) => {
      this.globalError.set(errorMessage(error));
    });
  }

  skillSnapshot(scope: PluginScope): PluginServiceSnapshot | null {
    return this.skillSnapshots()[skillScopeKey(scope)] ?? null;
  }

  skillIsLoading(scope: PluginScope): boolean {
    return this.skillLoading()[skillScopeKey(scope)] ?? false;
  }

  skillError(scope: PluginScope): string {
    return this.skillErrors()[skillScopeKey(scope)] ?? "";
  }

  clearSkillError(scope: PluginScope): void {
    const key = skillScopeKey(scope);
    this.skillErrors.update((all) => (all[key] ? { ...all, [key]: "" } : all));
  }

  dismissError(sessionId?: string | null): void {
    if (sessionId) {
      this.setError(sessionId, "");
    }
    if (this.globalError()) {
      this.globalError.set("");
    }
  }

  skillMutating(scope: PluginScope): boolean {
    return this.skillMutations()[skillScopeKey(scope)] ?? false;
  }

  refreshSkills(scope: PluginScope): Promise<PluginServiceSnapshot | null> {
    const key = skillScopeKey(scope);
    const requestId = `skills-query-${++this.skillRequestSeq}`;
    const revision = this.skillRevisions.get(key) ?? 0;
    this.skillLoading.update((all) => ({ ...all, [key]: true }));
    this.skillErrors.update((all) => ({ ...all, [key]: "" }));
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        if (!this.skillQueries.delete(requestId)) return;
        if (this.skillLatestQueries.get(key) === requestId) {
          this.skillLatestQueries.delete(key);
          this.skillLoading.update((all) => ({ ...all, [key]: false }));
          this.skillErrors.update((all) => ({ ...all, [key]: t("settings.skills.error.timeout") }));
        }
        resolve(null);
      }, SKILL_REQUEST_TIMEOUT_MS);
      this.skillQueries.set(requestId, { key, revision, timer, resolve });
      this.skillLatestQueries.set(key, requestId);
      const sent = this.command({
        QuerySkills: {
          request_id: requestId,
          scope,
          session_id: null,
        },
      });
      if (!sent) {
        clearTimeout(timer);
        this.skillQueries.delete(requestId);
        this.skillLatestQueries.delete(key);
        this.skillLoading.update((all) => ({ ...all, [key]: false }));
        this.skillErrors.update((all) => ({ ...all, [key]: t("store.agent_unavailable") }));
        resolve(null);
      }
    });
  }

  saveSkill(scope: PluginScope, dirName: string, markdown: string, create: boolean): Promise<void> {
    return this.manageSkill({
      kind: create ? "create" : "update",
      data: { scope, dir_name: dirName, markdown },
    });
  }

  deleteSkill(scope: PluginScope, dirName: string): Promise<void> {
    return this.manageSkill({ kind: "delete", data: { scope, dir_name: dirName } });
  }

  setSkillEnabled(skill: PluginSkillInfo, scope: PluginScope, enabled: boolean): Promise<void> {
    const key = skillScopeKey(scope);
    if (this.skillMutations()[key]) {
      return Promise.reject(new Error(t("settings.skills.error.concurrent")));
    }
    this.skillSnapshots.update((all) => {
      const snapshot = all[key];
      if (!snapshot) return all;
      return {
        ...all,
        [key]: {
          ...snapshot,
          skills: {
            ...snapshot.skills,
            skills: snapshot.skills.skills.map((item) =>
              item.path === skill.path ? { ...item, enabled } : item
            ),
          },
        },
      };
    });
    return this.manageSkill(
      { kind: "set_enabled", data: { scope, path: skill.path, enabled } },
      { path: skill.path, enabled: skill.enabled },
    );
  }

  private manageSkill(action: SkillAction, rollback?: { path: string; enabled: boolean }): Promise<void> {
    const scope = skillActionScope(action);
    const key = skillScopeKey(scope);
    if (this.skillMutations()[key]) {
      return Promise.reject(new Error(t("settings.skills.error.concurrent")));
    }
    const revision = (this.skillRevisions.get(key) ?? 0) + 1;
    this.skillRevisions.set(key, revision);
    this.skillMutations.update((all) => ({ ...all, [key]: true }));
    this.skillErrors.update((all) => ({ ...all, [key]: "" }));
    const requestId = `skills-action-${++this.skillRequestSeq}`;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        const pending = this.skillActions.get(requestId);
        if (!pending) return;
        this.skillActions.delete(requestId);
        this.skillMutations.update((all) => ({ ...all, [key]: false }));
        if (rollback) this.rollbackSkillEnable(key, revision, rollback);
        const error = new Error(t("settings.skills.error.timeout"));
        this.skillErrors.update((all) => ({ ...all, [key]: error.message }));
        reject(error);
      }, SKILL_REQUEST_TIMEOUT_MS);
      this.skillActions.set(requestId, { key, revision, rollback, timer, resolve, reject });
      const sent = this.command({ ManageSkill: { request_id: requestId, action } });
      if (!sent) {
        clearTimeout(timer);
        this.skillActions.delete(requestId);
        this.skillMutations.update((all) => ({ ...all, [key]: false }));
        if (rollback) this.rollbackSkillEnable(key, revision, rollback);
        const error = new Error(t("store.agent_unavailable"));
        this.skillErrors.update((all) => ({ ...all, [key]: error.message }));
        reject(error);
      }
    });
  }

  private rollbackSkillEnable(
    key: string,
    revision: number,
    rollback: { path: string; enabled: boolean },
  ): void {
    if (this.skillRevisions.get(key) !== revision) return;
    this.skillSnapshots.update((all) => {
      const snapshot = all[key];
      if (!snapshot) return all;
      return {
        ...all,
        [key]: {
          ...snapshot,
          skills: {
            ...snapshot.skills,
            skills: snapshot.skills.skills.map((item) =>
              item.path === rollback.path ? { ...item, enabled: rollback.enabled } : item
            ),
          },
        },
      };
    });
  }

  private resolveSkillQuery(data: Payload): void {
    const requestId = data.request_id as string;
    const pending = this.skillQueries.get(requestId);
    if (!pending) return;
    clearTimeout(pending.timer);
    this.skillQueries.delete(requestId);
    if (this.skillLatestQueries.get(pending.key) !== requestId) {
      pending.resolve(this.skillSnapshots()[pending.key] ?? null);
      return;
    }
    this.skillLatestQueries.delete(pending.key);
    this.skillLoading.update((all) => ({ ...all, [pending.key]: false }));
    const outcome = data.result as { Ok?: PluginServiceSnapshot; Err?: unknown };
    if (outcome && typeof outcome === "object" && "Err" in outcome) {
      if ((this.skillRevisions.get(pending.key) ?? 0) === pending.revision) {
        this.skillErrors.update((all) => ({ ...all, [pending.key]: errorMessage(outcome.Err) }));
      }
      pending.resolve(null);
      return;
    }
    const snapshot = outcome?.Ok ?? null;
    if (snapshot && (this.skillRevisions.get(pending.key) ?? 0) === pending.revision) {
      this.skillSnapshots.update((all) => ({ ...all, [pending.key]: snapshot }));
      this.skillErrors.update((all) => ({ ...all, [pending.key]: "" }));
    }
    pending.resolve(snapshot);
  }

  private resolveSkillAction(data: Payload): void {
    const requestId = data.request_id as string;
    const pending = this.skillActions.get(requestId);
    if (!pending) return;
    clearTimeout(pending.timer);
    this.skillActions.delete(requestId);
    this.skillMutations.update((all) => ({ ...all, [pending.key]: false }));
    const outcome = data.result as { Ok?: PluginServiceSnapshot; Err?: unknown };
    if (outcome && typeof outcome === "object" && "Err" in outcome) {
      if (pending.rollback) this.rollbackSkillEnable(pending.key, pending.revision, pending.rollback);
      const error = new Error(errorMessage(outcome.Err));
      this.skillErrors.update((all) => ({ ...all, [pending.key]: error.message }));
      pending.reject(error);
      return;
    }
    const snapshot = outcome?.Ok;
    if (snapshot && (this.skillRevisions.get(pending.key) ?? 0) === pending.revision) {
      this.skillSnapshots.update((all) => ({ ...all, [pending.key]: snapshot }));
    }
    this.skillErrors.update((all) => ({ ...all, [pending.key]: "" }));
    pending.resolve();
  }

  async installPlugin(
    packagePath: string,
    rootPath: string,
    options?: {
      readonly packageFile?: { readonly name?: string; readonly base64: string } | null;
      readonly rootFile?: { readonly name?: string; readonly base64: string } | null;
    },
  ): Promise<void> {
    try {
      await this.agent.installPlugin(packagePath, rootPath, options);
    } catch (error) {
      this.globalError.set(errorMessage(error));
      throw error;
    }
  }

  uninstallPlugin(plugin: PluginPackageInfo): void {
    void this.agent.uninstallPlugin(plugin.id, plugin.digest).catch((error) => {
      this.globalError.set(errorMessage(error));
    });
  }

  refreshPluginMarketplaces(): void {
    void this.agent.marketplaceSources().then((sources) => {
      this.pluginMarketplaces.set(sources as PluginMarketplaceSource[]);
    }, (error) => {
      this.globalError.set(errorMessage(error));
    });
  }

  selectPluginMarketplace(id: string): void {
    if (this.pluginMarketplaces().some((source) => source.id === id)) {
      this.activePluginMarketplace.set(id);
    }
  }

  async previewPluginMarketplace(indexUrl: string): Promise<PluginMarketplacePreview> {
    return (await this.agent.previewMarketplace(indexUrl)) as PluginMarketplacePreview;
  }

  async addPluginMarketplace(preview: PluginMarketplacePreview): Promise<string> {
    const sources = (await this.agent.addMarketplace(JSON.stringify(preview))) as PluginMarketplaceSource[];
    this.pluginMarketplaces.set(sources);
    return sources.find((source) => source.index_url === preview.index_url)?.id ?? preview.id;
  }

  async removePluginMarketplace(id: string): Promise<void> {
    const sources = (await this.agent.removeMarketplace(id)) as PluginMarketplaceSource[];
    this.pluginMarketplaces.set(sources);
    this.pluginCatalog.update((all) => {
      const next = { ...all };
      delete next[id];
      return next;
    });
    this.pluginMarketplaceLoading.update((all) => {
      const next = { ...all };
      delete next[id];
      return next;
    });
    this.pluginMarketplaceErrors.update((all) => {
      const next = { ...all };
      delete next[id];
      return next;
    });
    if (this.activePluginMarketplace() === id) this.activePluginMarketplace.set("official");
  }

  async refreshMarketplace(sourceId = this.activePluginMarketplace()): Promise<void> {
    const source = this.pluginMarketplaces().find((item) => item.id === sourceId);
    if (!source || this.pluginMarketplaceLoading()[sourceId]) return;
    this.pluginMarketplaceLoading.update((all) => ({ ...all, [sourceId]: true }));
    this.pluginMarketplaceErrors.update((all) => ({ ...all, [sourceId]: "" }));
    try {
      const catalog = (await this.agent.marketplaceCatalog(source.index_url)) as PluginMarketplaceCatalog;
      if (!this.pluginMarketplaces().some((item) => item.id === sourceId)) return;
      this.pluginCatalog.update((all) => ({ ...all, [sourceId]: catalog.packages }));
    } catch (error) {
      if (!this.pluginMarketplaces().some((item) => item.id === sourceId)) return;
      this.pluginMarketplaceErrors.update((all) => ({ ...all, [sourceId]: errorMessage(error) }));
    } finally {
      if (this.pluginMarketplaces().some((item) => item.id === sourceId)) {
        this.pluginMarketplaceLoading.update((all) => ({ ...all, [sourceId]: false }));
      }
    }
  }

  async installMarketplacePlugin(
    plugin: PluginMarketplacePackage,
    sourceId = this.activePluginMarketplace(),
  ): Promise<boolean> {
    const source = this.pluginMarketplaces().find((item) => item.id === sourceId);
    if (!source || this.pluginMarketplaceInstalling()) return false;
    this.pluginMarketplaceInstalling.set({ sourceId, packageId: plugin.id });
    this.pluginMarketplaceErrors.update((all) => ({ ...all, [sourceId]: "" }));
    try {
      await this.agent.installMarketplacePlugin(JSON.stringify(plugin), source.index_url, null);
      return true;
    } catch (error) {
      this.pluginMarketplaceErrors.update((all) => ({ ...all, [sourceId]: errorMessage(error) }));
      return false;
    } finally {
      this.pluginMarketplaceInstalling.set(null);
    }
  }

  async updateBackendPluginFromMarketplace(
    plugin: PluginPackageInfo,
  ): Promise<"updated" | "up_to_date" | "not_found"> {
    const sources = this.pluginMarketplaces();
    if (sources.length === 0) return "not_found";
    for (const source of sources) {
      let packages: PluginMarketplacePackage[] = [];
      try {
        const catalog = (await this.agent.marketplaceCatalog(
          source.index_url,
        )) as PluginMarketplaceCatalog;
        if (Array.isArray(catalog?.packages)) {
          packages = catalog.packages;
          this.pluginCatalog.update((all) => ({ ...all, [source.id]: packages }));
        }
      } catch {
        continue;
      }
      const match = packages.find((pkg) => pkg.id === plugin.id);
      if (!match) continue;
      const hasPigpkg = (match.files ?? []).some((file) =>
        file.path.toLowerCase().endsWith(".pigpkg"),
      );
      if (!hasPigpkg) return "not_found";
      if (match.digest && match.digest === plugin.digest) {
        return "up_to_date";
      }
      await this.agent.installMarketplacePlugin(JSON.stringify(match), source.index_url, null);
      this.syncPlugins();
      return "updated";
    }
    return "not_found";
  }

  readPluginConfig(
    plugin: PluginPackageInfo,
    key: string,
    sessionId?: string | null,
  ): Promise<unknown> {
    return this.pluginConfigRequest(plugin, { kind: "read_config", data: { path: key } }, sessionId);
  }

  writePluginConfig(
    plugin: PluginPackageInfo,
    key: string,
    value: unknown,
    sessionId?: string | null,
  ): Promise<unknown> {
    return this.pluginConfigRequest(
      plugin,
      { kind: "write_config", data: { path: key, value } },
      sessionId,
    );
  }

  private pluginConfigRequest(
    plugin: PluginPackageInfo,
    action: { kind: "read_config" | "write_config"; data: { path: string; value?: unknown } },
    sessionId?: string | null,
  ): Promise<unknown> {
    const requestId = `plugin-config-${++this.pluginConfigSeq}`;
    return new Promise((resolve, reject) => {
      this.pluginConfigPending.set(requestId, { resolve, reject });
      const sent = this.command({
        PluginAction: {
          request_id: requestId,
          package: plugin.id,
          digest: plugin.digest,
          action,
          session_id: sessionId ?? null,
        },
      }, sessionId ?? undefined);
      if (!sent) {
        this.pluginConfigPending.delete(requestId);
        reject(new Error(t("store.agent_unavailable")));
      }
    });
  }

  /** Store a package's owned credential (a provider key) in the host
   * credential store. The plugin can use it but never reads it back. */
  setPluginSecret(plugin: PluginPackageInfo, credential: string, secret: string): Promise<unknown> {
    return this.pluginSecretRequest(plugin, credential, secret);
  }

  clearPluginSecret(plugin: PluginPackageInfo, credential: string): Promise<unknown> {
    return this.pluginSecretRequest(plugin, credential, null);
  }

  private pluginSecretRequest(
    plugin: PluginPackageInfo,
    credential: string,
    secret: string | null,
  ): Promise<unknown> {
    const requestId = `plugin-secret-${++this.pluginSecretSeq}`;
    return new Promise((resolve, reject) => {
      this.pluginSecretPending.set(requestId, { resolve, reject });
      const sent = this.command(
        secret === null
          ? {
            ClearPluginSecret: {
              request_id: requestId,
              package: plugin.id,
              digest: plugin.digest,
              credential,
            },
          }
          : {
            SetPluginSecret: {
              request_id: requestId,
              package: plugin.id,
              digest: plugin.digest,
              credential,
              secret,
            },
          },
      );
      if (!sent) {
        this.pluginSecretPending.delete(requestId);
        reject(new Error(t("store.agent_unavailable")));
      }
    });
  }

  setPluginOrder(order: string[]): void {
    this.pluginOrder.set([...new Set(order)]);
  }

  pluginCommands(): Array<{
    instance: string;
    title: string;
    command: PluginCommand;
  }> {
    return this.pluginPackages()
      .filter((pkg) => pkg.enabled && this.pluginRuntime()[pluginInstance(pkg)]?.state === "active")
      .flatMap((pkg) => {
        const instance = pluginInstance(pkg);
        const dynamic = this.pluginRuntimeContributions()[`${pkg.id}:${pkg.digest}`]?.commands ?? [];
        // A backend may re-register a manifest command with a runtime
        // definition; the runtime one wins instead of listing it twice.
        const byId = new Map<string, PluginCommand>();
        for (const command of pkg.contributions.commands ?? []) byId.set(command.id, command);
        for (const command of dynamic) byId.set(command.id, command);
        return [...byId.values()]
          .filter((command) => command.enabled)
          .map((command) => ({
            instance,
            command,
            title: command.title["zh-CN"] ?? command.title.en ?? command.id,
          }));
      })
      .sort((a, b) => a.command.order - b.command.order || a.command.id.localeCompare(b.command.id));
  }

  runPluginCommand(instance: string, commandId: string): void {
    void this.agent.dispatchPluginCommand(instance, commandId).catch((error) => {
      this.globalError.set(errorMessage(error));
    });
  }

  invokePluginUi<T = unknown>(packageId: string, method: string, params?: unknown): Promise<T> {
    return this.agent.invokePluginUi<T>(packageId, method, params);
  }

  retryPlugin(plugin: PluginPackageInfo): void {
    void this.agent.retryPlugin(plugin.id, plugin.digest).catch((error) => {
      this.globalError.set(errorMessage(error));
    });
  }

  setPluginEnabled(plugin: PluginPackageInfo, enabled: boolean): void {
    void this.agent.setPluginEnabled(plugin.id, plugin.digest, enabled).catch((error) => {
      this.globalError.set(errorMessage(error));
    });
  }

  private async loadPluginThemes(packages: PluginPackageInfo[]): Promise<void> {
    const loadId = ++this.themeLoadId;
    try {
      const runtime = this.pluginRuntime();
      const contributions = this.pluginRuntimeContributions();
      const projected = packages.map((pkg) => {
        const dynamic = contributions[`${pkg.id}:${pkg.digest}`] ?? {};
        const needsEngine = pkg.backend != null;
        // A runtime theme replaces the manifest theme of the same id.
        const themes = new Map<string, { id: string; entry: string }>();
        for (const theme of pkg.contributions.themes ?? []) themes.set(theme.id, theme);
        for (const theme of dynamic.themes ?? []) themes.set(theme.id, theme);
        return {
          ...pkg,
          enabled: pkg.enabled && (!needsEngine || runtime[pluginInstance(pkg)]?.state === "active"),
          contributions: {
            ...pkg.contributions,
            themes: [...themes.values()],
          },
        };
      });
      const result = (await this.agent.loadThemes(JSON.stringify(projected))) as {
        themes: PluginThemeDefinition[];
        errors: string[];
      };
      if (loadId !== this.themeLoadId) return;
      this.pluginThemes.set(result.themes);
      this.themeError.set(result.errors.join("\n"));
    } catch (error) {
      if (loadId === this.themeLoadId) this.themeError.set(errorMessage(error));
    }
  }

  private reduce(event: Record<string, any>): void {
    const kind = eventKind(event);
    const data = event[kind] ?? {};
    const sessionId = typeof data.session_id === "string" ? data.session_id : null;
    if (kind !== "ConversationTextDelta" && this.pendingTextDeltas.size > 0) {
      this.flushPendingTextDeltas();
    }
    switch (kind) {
      case "WorkspaceList":
        this.workspaces.set(data.workspaces as WorkspaceMeta[]);
        break;
      case "BotList": {
        const incoming = (data.bots ?? []) as BotProfile[];
        const desired = this.desiredBotId;
        if (desired && !incoming.some((item) => item.bot_id === desired)) {
          const pending = this.bots().find((item) => item.bot_id === desired);
          this.bots.set(pending ? [...incoming, pending] : incoming);
        } else {
          this.bots.set(incoming);
        }
        break;
      }
      case "BotUpdated": {
        const updated = data.bot as BotProfile;
        if (updated?.bot_id) {
          this.bots.update((list) => {
            const exists = list.some((item) => item.bot_id === updated.bot_id);
            return exists
              ? list.map((item) => (item.bot_id === updated.bot_id ? updated : item))
              : [...list, updated];
          });
        }
        break;
      }
      case "BotDeleted": {
        const deletedId = data.bot_id as string;
        if (deletedId) {
          this.bots.update((list) => list.filter((item) => item.bot_id !== deletedId));
        }
        break;
      }
      case "SessionList": {
        const all = data.sessions as SessionMeta[];
        const sessions = all.filter((item) => !item.archived);
        const archived = all
          .filter((item) => item.archived)
          .sort((a, b) => b.updated_at - a.updated_at);
        this.sessions.set(sessions);
        this.archivedSessions.set(archived);
        const nextChannelMap: Record<string, string> = {};
        for (const item of sessions) {
          if (item.channel_id) nextChannelMap[item.id] = item.channel_id;
        }
        if (Object.keys(nextChannelMap).length > 0) {
          this.sessionChannels.update((prev) => ({ ...prev, ...nextChannelMap }));
        }
        if (this.autoOpen && !this.current() && sessions.length > 0) {
          this.autoOpen = false;
          const wantBot = this.workMode() === "bot";
          const initial = sessions.find((item) => !item.channel_id && Boolean(item.bot_id) === wantBot);
          if (initial) {
            this.pendingOpenSessionId = initial.id;
            if ((this.items()[initial.id]?.length ?? 0) === 0) {
              this.loadingSessionId.set(initial.id);
              this.currentTitle.set(initial.title || t("store.current_session"));
            }
            this.agent.openSession(initial.id);
          }
        }
        break;
      }
      case "ConversationSnapshot": {
        const agentId = typeof data.agent_id === "string" ? data.agent_id : null;
        const runId = typeof data.run_id === "string" ? data.run_id : null;
        const items = (data.items ?? []) as ChatItem[];
        if (agentId) {
          const key = `${sessionId!}:${agentId}`;
          this.subagents.update((all) => {
            const previous = all[key];
            if (runId && previous?.runId && previous.runId !== runId) return all;
            return {
              ...all,
              [key]: {
                sessionId: sessionId!,
                agentId,
                runId: runId ?? previous?.runId ?? null,
                title: data.title ?? previous?.title ?? "",
                subtitle: data.subtitle ?? previous?.subtitle ?? "",
                items: previous ? this.mergeConversationSnapshot(items, previous.items) : items,
                running: data.running ?? previous?.running ?? false,
              },
            };
          });
        } else {
          batch(() => {
            const opt = this.optimisticUser();
            if (opt && (opt.sessionId === sessionId || opt.sessionId === null)) {
              const lastUser = items.findLast((entry) => entry.kind === "user");
              if (lastUser) {
                if (lastUser.id !== opt.tempId) {
                  this.rowKeyAliases.set(`item-${lastUser.id}`, `item-${opt.tempId}`);
                }
                this.optimisticUser.set(null);
              }
            }
            this.items.update((all) => ({ ...all, [sessionId!]: items }));
            if (this.loadingSessionId() === sessionId) {
              this.clearLoadingSession();
            }
          });
          if (Array.isArray(data.turns)) {
            const restoredTurns: TurnState[] = data.turns.map((raw: Record<string, any>) => ({
              id: String(raw.id ?? ""),
              status: raw.status === "running" || raw.status === "stopped" ? raw.status : "done",
              startedAt: typeof raw.started_at_ms === "number" ? raw.started_at_ms : 0,
              durationMs: typeof raw.duration_ms === "number" ? raw.duration_ms : undefined,
              stats: raw.stats ?? null,
              finishReason: raw.finish_reason ?? null,
              changes: Array.isArray(raw.changes) ? raw.changes : [],
              hooks: Array.isArray(raw.hooks) ? raw.hooks : [],
            }));
            this.turns.update((all) => ({ ...all, [sessionId!]: restoredTurns }));
            const activeTurn = restoredTurns.findLast((turn) => turn.status === "running");
            if (activeTurn) this.activeTurns.set(sessionId!, activeTurn.id);
            else this.activeTurns.delete(sessionId!);
          }
          this.setRunning(sessionId!, data.running ?? false);
          if (!(data.running ?? false)) this.clearRetry(sessionId!);
        }
        break;
      }
      case "ConversationUpdate": {
        const agentId = typeof data.agent_id === "string" ? data.agent_id : null;
        const runId = typeof data.run_id === "string" ? data.run_id : null;
        const item = data.item as ChatItem;
        if (agentId) {
          const key = `${sessionId!}:${agentId}`;
          this.subagents.update((all) => {
            const previous = all[key] ?? {
              sessionId: sessionId!,
              agentId,
              title: "",
              subtitle: "",
              items: [],
              running: true,
              runId,
            };
            if (runId && previous.runId && previous.runId !== runId) return all;
            return {
              ...all,
              [key]: {
                ...previous,
                runId: runId ?? previous.runId ?? null,
                items: this.upsertConversationItems(previous.items, item),
              },
            };
          });
        } else {
          if (item && item.kind !== "user") this.clearRetry(sessionId!);
          batch(() => {
            if (item && item.kind === "user") {
              const opt = this.optimisticUser();
              if (opt && (opt.sessionId === sessionId || opt.sessionId === null)) {
                if (item.id !== opt.tempId) {
                  this.rowKeyAliases.set(`item-${item.id}`, `item-${opt.tempId}`);
                }
                this.optimisticUser.set(null);
              }
            }
            this.updateItems(sessionId!, (items) => this.upsertConversationItems(items, item));
          });
        }
        break;
      }
      case "ConversationTextDelta": {
        const agentId = typeof data.agent_id === "string" ? data.agent_id : null;
        const runId = typeof data.run_id === "string" ? data.run_id : null;
        const itemId = typeof data.item_id === "string" ? data.item_id : "";
        const field = data.field === "detail" || data.field === "output" ? data.field : "text";
        const delta = typeof data.delta === "string" ? data.delta : "";
        if (!sessionId || !itemId || !delta) break;
        if (!agentId) this.clearRetry(sessionId);
        const key = `${sessionId}\0${agentId ?? ""}\0${itemId}\0${field}`;
        const existing = this.pendingTextDeltas.get(key);
        if (existing) {
          existing.chunks.push(delta);
          if (runId) existing.runId = runId;
        } else {
          this.pendingTextDeltas.set(key, {
            sessionId,
            agentId,
            runId,
            itemId,
            field,
            chunks: [delta],
          });
        }
        if (this.textDeltaTimer === null) {
          this.textDeltaTimer = setTimeout(() => {
            this.textDeltaTimer = null;
            this.flushPendingTextDeltas();
          }, 32);
        }
        break;
      }
      case "ConversationRemove": {
        const agentId = typeof data.agent_id === "string" ? data.agent_id : null;
        const runId = typeof data.run_id === "string" ? data.run_id : null;
        const ids = new Set<string>((data.item_ids ?? []) as string[]);
        if (agentId) {
          const key = `${sessionId!}:${agentId}`;
          this.subagents.update((all) => {
            const previous = all[key];
            if (!previous || (runId && previous.runId && previous.runId !== runId)) return all;
            return {
              ...all,
              [key]: { ...previous, items: previous.items.filter((item) => !ids.has(item.id)) },
            };
          });
        } else {
          this.updateItems(sessionId!, (items) => items.filter((item) => !ids.has(item.id)));
        }
        break;
      }
      case "ConversationStatus": {
        const key = `${sessionId!}:${data.agent_id}`;
        const runId = typeof data.run_id === "string" ? data.run_id : null;
        const running = data.running === true;
        this.subagents.update((all) => {
          const previous = all[key];
          if (!previous || (!running && runId && previous.runId && previous.runId !== runId)) {
            return all;
          }
          return {
            ...all,
            [key]: {
              ...previous,
              runId: runId ?? previous.runId ?? null,
              running,
            },
          };
        });
        break;
      }
      case "SessionConfigured": {
        const configuredChannelId = typeof data.channel_id === "string" && data.channel_id.length > 0
          ? data.channel_id
          : null;
        if (configuredChannelId) {
          this.sessionChannels.update((all) => ({ ...all, [sessionId!]: configuredChannelId }));
          this.configurations.update((all) => ({
            ...all,
            [sessionId!]: {
              providerId: data.provider_id ?? null,
              modelId: data.model_id ?? null,
              reasoningLevel: data.reasoning_level ?? null,
              permissions: data.permissions ?? permissionsForMode("auto"),
              planEnabled: data.plan_enabled ?? false,
              botId: data.bot_id ?? null,
              global: Boolean(data.global),
              remoteDeviceId: typeof data.remote_device_id === "string" && data.remote_device_id.length > 0
                ? data.remote_device_id
                : null,
            },
          }));
          break;
        }
        this.autoOpen = false;
        const configuredBotId = typeof data.bot_id === "string" && data.bot_id.length > 0 ? data.bot_id : null;
        if (configuredBotId) {
          if (this.pendingBotMainSession === configuredBotId) {
            this.pendingBotMainSession = null;
          }
          const remembered = this.botMainSessions()[configuredBotId];
          const exists = remembered ? this.sessions().some((s) => s.id === remembered && !s.archived) : false;
          if (!remembered || !exists) {
            this.botMainSessions.update((map) => ({ ...map, [configuredBotId]: sessionId! }));
          }
        }
        // Only switch focus when this SessionConfigured corresponds to a
        // client-initiated open/create (or warm reconfiguration of the active
        // session), so background Bot dispatches, @Orchestrator expert turns,
        // routines, or other connected devices never hijack the user's focus.
        const isCurrentSession = this.current() === sessionId;
        const isPendingOpen = this.pendingOpenSessionId === sessionId;
        if (isPendingOpen) {
          this.pendingOpenSessionId = null;
        }
        const pendingNewIdx = this.pendingNewSessions.findIndex(
          (entry) => (entry.botId ?? null) === configuredBotId,
        );
        const isPendingNew = pendingNewIdx >= 0;
        if (isPendingNew) {
          this.pendingNewSessions.splice(pendingNewIdx, 1);
        }
        const isInitialSnapshot = this.isSnapshotBatch && this.current() === null;
        const clientInitiated = isCurrentSession || isPendingOpen || isPendingNew || isInitialSnapshot;

        // Ignore stale in-flight SessionConfigured responses from a Bot the user
        // already navigated away from so rapid contact switching never hijacks focus.
        const staleBotSwitch = Boolean(
          configuredBotId
          && this.workMode() === "bot"
          && this.desiredBotId
          && this.desiredBotId !== configuredBotId,
        );
        const shouldFocus = clientInitiated && !staleBotSwitch;
        const configuredRemote = typeof data.remote_device_id === "string" && data.remote_device_id.length > 0
          ? data.remote_device_id
          : (data.global ? null : (this.sessions().find((s) => s.id === sessionId)?.remote_device_id ?? null));
        if (shouldFocus) {
          const configuredCwd = typeof data.cwd === "string" ? data.cwd : "";
          const isPrivateBotWs = !configuredRemote && AgentStore.isPrivateBotWorkspace(configuredCwd, configuredBotId);
          batch(() => {
            const opt = this.optimisticUser();
            if (opt && opt.sessionId === null && this.pendingSubmission) {
              this.optimisticUser.set({ ...opt, sessionId: sessionId! });
            }
            this.current.set(sessionId);
          });
          if (configuredBotId && this.workMode() === "bot") {
            this.heroBotId.set(configuredBotId);
            if (data.global) {
              this.heroGlobal.set(true);
              this.heroCwd.set(null);
              this.heroRemoteDeviceId.set(null);
            } else if (isPrivateBotWs) {
              this.heroGlobal.set(false);
              this.heroCwd.set(null);
              this.heroRemoteDeviceId.set(null);
            } else if (configuredCwd.length > 0) {
              this.heroGlobal.set(false);
              this.heroCwd.set(configuredCwd);
              this.heroRemoteDeviceId.set(configuredRemote);
            }
          }
          if (!data.global && configuredCwd.length > 0 && !isPrivateBotWs) {
            const cwdChanged = configuredCwd !== this.cwd() || configuredRemote !== this.remoteDeviceId();
            if (cwdChanged) {
              this.closeGitDiff();
              this.gitBranches.set([]);
            }
            this.cwd.set(configuredCwd);
            this.remoteDeviceId.set(configuredRemote);
            this.refreshGitStatus();
          }
        }
        const cold = !this.configuredSessions.has(sessionId!);
        this.configuredSessions.add(sessionId!);
        if (cold) {
          this.activeTurns.delete(sessionId!);
          this.items.update((all) => ({ ...all, [sessionId!]: [] }));
          this.turns.update((all) => ({ ...all, [sessionId!]: [] }));
          this.sessionChanges.update((all) => ({ ...all, [sessionId!]: {} }));
          this.retrying.update((all) => ({ ...all, [sessionId!]: null }));
          this.hookRunning.update((all) => ({ ...all, [sessionId!]: null }));
          this.projectHooks.update((all) => ({ ...all, [sessionId!]: null }));
        }
        this.configurations.update((all) => ({
          ...all,
          [sessionId!]: {
            providerId: data.provider_id ?? null,
            modelId: data.model_id ?? null,
            reasoningLevel: data.reasoning_level ?? null,
            permissions: data.permissions ?? permissionsForMode("auto"),
            planEnabled: data.plan_enabled ?? false,
            botId: data.bot_id ?? null,
            global: Boolean(data.global),
            remoteDeviceId: configuredRemote,
          },
        }));
        if (!shouldFocus) break;
        this.syncCurrentModelName(data.model || "");
        this.currentTitle.set(
          this.sessions().find((item) => item.id === sessionId)?.title ?? t("store.current_session"),
        );
        const pending = this.pendingSubmission;
        this.pendingSubmission = null;
        if (pending && this.projectTrustRequired()) {
          batch(() => {
            this.optimisticUser.set(null);
            this.draft.set(pending.text);
            this.draftFiles.set([...pending.files]);
            this.draftSkills.set([...pending.skills]);
            this.draftSessions.set([...(pending.referencedSessions ?? [])]);
            this.draftImages.set(pending.images.map((image) => composerImage(image)));
          });
          this.requestProjectTrust();
        } else if (pending) {
          if (pending.taskForBinding && sessionId) {
            void this.upsertTask({
              ...pending.taskForBinding,
              active_session_id: sessionId,
              status: pending.taskForBinding.status === "done" || pending.taskForBinding.status === "cancelled"
                ? pending.taskForBinding.status
                : "in_progress",
              updated_at_ms: Date.now(),
            }).catch(() => {});
          }
          const refs = pending.referencedSessions ?? [];
          this.command(
            refs.length > 0
              ? {
                  SendMessageWithReferences: {
                    session_id: sessionId!,
                    content: pending.text,
                    files: pending.files,
                    skills: pending.skills,
                    referenced_sessions: refs,
                    images: pending.images,
                    permissions: this.configuration().permissions,
                    delivery: pending.delivery,
                  },
                }
              : {
                  SendMessage: {
                    session_id: sessionId!,
                    content: pending.text,
                    files: pending.files,
                    skills: pending.skills,
                    images: pending.images,
                    permissions: this.configuration().permissions,
                    delivery: pending.delivery,
                  },
                },
            sessionId!,
          );
        }
        break;
      }
      case "SessionReplayComplete":
        if (sessionId && this.loadingSessionId() === sessionId) {
          this.clearLoadingSession();
        }
        break;
      case "SessionTitleChanged":
        this.sessions.update((sessions) =>
          sessions.map((item) =>
            item.id === sessionId ? { ...item, title: data.title } : item,
          ),
        );
        if (this.current() === sessionId) this.currentTitle.set(data.title);
        break;
      case "GitInfo": {
        if (typeof data.cwd === "string" && data.cwd === this.cwd()) {
          const list = Array.isArray(data.branches) ? (data.branches as string[]) : [];
          this.gitBranches.set(list);
          if (typeof data.current_branch === "string" && data.current_branch.length > 0) {
            this.gitStatus.update((prev) =>
              prev ? { ...prev, is_git: true, branch: data.current_branch } : prev,
            );
          }
        }
        break;
      }
      case "GitStatus": {
        const snapshot = data as GitStatusSnapshot;
        if (snapshot.cwd === this.cwd()) {
          this.gitStatus.set(snapshot);
        }
        break;
      }
      case "BranchChanged":
        if (typeof data.cwd === "string" && data.cwd === this.cwd()) {
          this.closeGitDiff();
          this.gitStatus.update((prev) =>
            prev
              ? { ...prev, is_git: true, branch: data.branch ?? null }
              : { cwd: data.cwd, is_git: true, branch: data.branch ?? null, unstaged: [], staged: [] },
          );
          this.refreshGitStatus();
        }
        break;
      case "GitDiff": {
        const snapshot = data as GitDiffSnapshot;
        if (snapshot.cwd === this.cwd()) {
          this.gitDiff.set(snapshot);
        }
        break;
      }
      case "PluginSnapshot": {
        const generation = data.snapshot.generation as number;
        if (generation < this.pluginGeneration) break;
        this.pluginGeneration = generation;
        const packages = data.snapshot.packages as PluginPackageInfo[];
        const issues = (data.snapshot.errors ?? []) as { error: unknown }[];
        if (issues.length > 0) {
          this.themeError.set(issues.map((issue) => errorMessage(issue.error)).join("\n"));
        }
        this.pluginPackages.set(packages);
        this.pluginConflicts.set((data.snapshot.conflicts ?? []) as PluginContributionConflict[]);
        this.pluginRuntimeContributions.set(data.snapshot.runtime_contributions ?? {});
        void this.loadPluginThemes(packages);
        break;
      }
      case "SkillsSnapshot":
        this.resolveSkillQuery(data);
        break;
      case "SkillActionResult":
        this.resolveSkillAction(data);
        break;
      case "PluginActionResult": {
        const result = data.result as {
          request_id: string;
          result: { Ok?: unknown; Err?: { detail?: string } };
        };
        const pending = this.pluginConfigPending.get(result.request_id);
        if (pending) {
          this.pluginConfigPending.delete(result.request_id);
          const outcome = result.result;
          if (outcome && typeof outcome === "object" && "Err" in outcome && outcome.Err) {
            pending.reject(new Error(outcome.Err.detail ?? "plugin configuration failed"));
          } else {
            pending.resolve(outcome && typeof outcome === "object" && "Ok" in outcome ? outcome.Ok : null);
          }
        }
        break;
      }
      case "PluginSecretResult": {
        const result = data.result as { request_id: string; result: { Ok?: unknown; Err?: { detail?: string } } };
        const pending = this.pluginSecretPending.get(result.request_id);
        if (pending) {
          this.pluginSecretPending.delete(result.request_id);
          const outcome = result.result;
          if (outcome && typeof outcome === "object" && "Err" in outcome && outcome.Err) {
            pending.reject(new Error(outcome.Err.detail ?? "plugin credential update failed"));
          } else {
            pending.resolve(null);
          }
        }
        break;
      }
      case "ConfigSnapshot":
        if (this.pendingConfigSaves > 0) {
          this.pendingConfigSaves -= 1;
          if (this.pendingConfigSaves > 0) break;
        }
        this.config.set(data.config as AppConfig);
        this.clearTrustedProjectHooks();
        this.syncCurrentModelName(this.currentModel());
        this.refreshSandboxStatus();
        this.checkReady();
        break;
      case "ProviderCredentials":
        this.providerCredentials.set(data.credentials ?? {});
        break;
      case "TestResult":
        this.testResults.update((all) => ({ ...all, [data.provider_id]: data.result }));
        this.testingProviders.update((all) => ({ ...all, [data.provider_id]: false }));
        break;
      case "ModelInfo":
        this.modelInfo.update((all) => ({ ...all, [data.id]: data.info ?? null }));
        break;
      case "MessageRecalled":
        this.turns.update((all) => ({ ...all, [sessionId!]: (all[sessionId!] ?? []).slice(0, -1) }));
        break;
      case "QueueChanged":
        this.updateQueue(sessionId!, { pending: data.items });
        break;
      case "SteerChanged":
        this.updateQueue(sessionId!, { steer: data.items });
        break;
      case "QueueDrainChanged":
        this.updateQueue(sessionId!, {
          paused: data.auto_drain ? null : (data.reason ?? "error"),
        });
        break;
      case "HeldQueuePrompt":
        this.updateQueue(sessionId!, { held: data.text });
        break;
      case "HeldQueueResolved":
        this.updateQueue(sessionId!, { held: null });
        break;
      case "ApprovalRequested": {
        this.clearRetry(sessionId!);
        let added = false;
        this.approvals.update((all) => {
          const queue = all[sessionId!] ?? [];
          if (queue.some((item) => item.requestId === data.request_id)) return all;
          added = true;
          return {
            ...all,
            [sessionId!]: [
              ...queue,
              {
                requestId: data.request_id,
                tool: data.tool,
                detail: data.detail,
                dangerKey: data.danger_key ?? null,
                requestedWriteRoots: data.requested_write_roots ?? [],
                availableDecisions: data.available_decisions ?? [],
                dispatchProvenance:
                  data.dispatch_provenance ?? this.dispatchStates()[sessionId!]?.provenance ?? null,
              },
            ],
          };
        });
        this.updateItems(sessionId!, (items) => {
          const index = items.findLastIndex((item) => item.kind === "tool" && item.tool === data.tool && item.status === "running");
          if (index < 0) return items;
          const next = [...items];
          next[index] = { ...next[index], approvalPending: true } as ToolItem;
          return next;
        });
        if (
          added
          && !this.isSnapshotBatch
          && !this.appForeground()
          && !this.notifiedRequests.has(data.request_id)
        ) {
          this.notifiedRequests.add(data.request_id);
          const name = this.sessionDisplayName(sessionId!);
          const detail = compactNotificationBody(data.detail ? `${data.tool}: ${data.detail}` : data.tool);
          this.notifications.notify(
            { kind: "session", sessionId: sessionId! },
            {
              title: t("notifications.approval.title", { name }),
              body: detail,
              critical: true,
            },
          );
        }
        break;
      }
      case "ApprovalResolved":
        this.notifiedRequests.delete(data.request_id);
        this.approvals.update((all) => ({
          ...all,
          [sessionId!]: (all[sessionId!] ?? []).filter((item) => item.requestId !== data.request_id),
        }));
        if (this.sessionPendingAttention(sessionId!) === 0 && this.sessionUnreadCount(sessionId!) === 0) {
          this.notifications.close(notificationIdForTarget({ kind: "session", sessionId: sessionId! }));
        }
        break;
      case "QuestionRequested": {
        this.clearRetry(sessionId!);
        const previousId = this.questions()[sessionId!]?.requestId;
        const dispatchState = this.dispatchStates()[sessionId!];
        const awaitingDispatcher = Boolean(
          data.awaiting_dispatcher
          ?? dispatchState?.awaiting_dispatcher_question_ids.includes(data.request_id),
        );
        const dispatchProvenance = data.dispatch_provenance ?? dispatchState?.provenance ?? null;
        const escalatedReason =
          data.escalated_reason
          ?? (dispatchState?.escalated_question_id === data.request_id ? dispatchState.escalated_reason ?? null : null);
        this.questions.update((all) => ({
          ...all,
          [sessionId!]: {
            requestId: data.request_id,
            questions: data.questions,
            dispatchProvenance,
            awaitingDispatcher,
            escalatedReason,
          },
        }));
        if (
          previousId !== data.request_id
          && !awaitingDispatcher
          && !this.isSnapshotBatch
          && !this.appForeground()
          && !this.notifiedRequests.has(data.request_id)
        ) {
          this.notifiedRequests.add(data.request_id);
          const name = this.sessionDisplayName(sessionId!);
          const firstQuestion = Array.isArray(data.questions) && data.questions[0]?.question
            ? String(data.questions[0].question)
            : "";
          this.notifications.notify(
            { kind: "session", sessionId: sessionId! },
            {
              title: t("notifications.question.title", { name }),
              body: compactNotificationBody(firstQuestion),
              critical: true,
            },
          );
        }
        break;
      }
      case "QuestionResolved":
        this.notifiedRequests.delete(data.request_id);
        if (this.questions()[sessionId!]?.requestId === data.request_id) {
          this.questions.update((all) => ({ ...all, [sessionId!]: null }));
        }
        if (this.sessionPendingAttention(sessionId!) === 0 && this.sessionUnreadCount(sessionId!) === 0) {
          this.notifications.close(notificationIdForTarget({ kind: "session", sessionId: sessionId! }));
        }
        break;
      case "PermissionsChanged":
        this.updateConfigurationFor(sessionId!, { permissions: data.permissions });
        break;
      case "PlanModeChanged":
        this.updateConfigurationFor(sessionId!, { planEnabled: data.enabled });
        break;
      case "SideQuestionStarted": {
        if (!sessionId) break;
        const sideId = String(data.side_id ?? "");
        const turnId = String(data.turn_id ?? "");
        const question = String(data.question ?? "");
        const quotedText = typeof data.quoted_text === "string" ? data.quoted_text : null;
        this.sideQuestions.update((all) => {
          const prev = all[sessionId];
          const turns = (prev?.sideId === sideId ? prev.turns : []).filter((item) => item.turnId !== turnId);
          const nextTurn: SideQuestionTurn = {
            turnId,
            question,
            quotedText,
            reasoning: "",
            text: "",
            tools: [],
            streaming: true,
          };
          return {
            ...all,
            [sessionId]: {
              sideId,
              open: prev?.open ?? true,
              draftQuote: prev?.draftQuote ?? null,
              turns: [...turns, nextTurn],
              running: true,
            },
          };
        });
        break;
      }
      case "SideQuestionDelta": {
        if (!sessionId) break;
        const sideId = String(data.side_id ?? "");
        const turnId = String(data.turn_id ?? "");
        const delta = String(data.delta ?? "");
        const deltaKind = data.kind === "reasoning" ? "reasoning" : "text";
        this.sideQuestions.update((all) => {
          const prev = all[sessionId];
          if (!prev || prev.sideId !== sideId) return all;
          const turns = prev.turns.map((item) => {
            if (item.turnId !== turnId) return item;
            return deltaKind === "reasoning"
              ? { ...item, reasoning: item.reasoning + delta }
              : { ...item, text: item.text + delta };
          });
          return { ...all, [sessionId]: { ...prev, turns } };
        });
        break;
      }
      case "SideQuestionTool": {
        if (!sessionId) break;
        const sideId = String(data.side_id ?? "");
        const turnId = String(data.turn_id ?? "");
        const callId = String(data.call_id ?? "");
        const toolName = String(data.tool ?? "");
        const summary = String(data.summary ?? "");
        const done = Boolean(data.done);
        const isError = Boolean(data.is_error);
        this.sideQuestions.update((all) => {
          const prev = all[sessionId];
          if (!prev || prev.sideId !== sideId) return all;
          const turns = prev.turns.map((item) => {
            if (item.turnId !== turnId) return item;
            const entry: SideQuestionToolItem = { callId, tool: toolName, summary, done, isError };
            const idx = item.tools.findIndex((tItem) => tItem.callId === callId);
            const tools = idx >= 0
              ? item.tools.map((tItem, i) => (i === idx ? entry : tItem))
              : [...item.tools, entry];
            return { ...item, tools };
          });
          return { ...all, [sessionId]: { ...prev, turns } };
        });
        break;
      }
      case "SideQuestionDone": {
        if (!sessionId) break;
        const sideId = String(data.side_id ?? "");
        const turnId = String(data.turn_id ?? "");
        const text = String(data.text ?? "");
        const reasoning = String(data.reasoning ?? "");
        const aborted = Boolean(data.aborted);
        const error = typeof data.error === "string" ? data.error : null;
        this.sideQuestions.update((all) => {
          const prev = all[sessionId];
          if (!prev || prev.sideId !== sideId) return all;
          const found = prev.turns.some((item) => item.turnId === turnId);
          const turns = found
            ? prev.turns.map((item) =>
                item.turnId === turnId
                  ? {
                      ...item,
                      text: text || item.text,
                      reasoning: reasoning || item.reasoning,
                      streaming: false,
                      aborted,
                      error,
                    }
                  : item,
              )
            : error
              ? [
                  ...prev.turns,
                  {
                    turnId: turnId || `err-${Date.now()}`,
                    question: "",
                    reasoning,
                    text,
                    tools: [],
                    streaming: false,
                    aborted,
                    error,
                  },
                ]
              : prev.turns;
          return { ...all, [sessionId]: { ...prev, turns, running: false } };
        });
        break;
      }
      case "SideQuestionClosed": {
        if (!sessionId) break;
        const sideId = String(data.side_id ?? "");
        this.sideQuestions.update((all) => {
          const prev = all[sessionId];
          if (!prev || prev.sideId !== sideId) return all;
          const next = { ...all };
          delete next[sessionId];
          return next;
        });
        break;
      }
      case "TurnStarted": {
        const turn: TurnState = {
          id: data.turn_id,
          status: "running",
          startedAt: Date.now(),
          changes: [],
          hooks: [],
        };
        this.activeTurns.set(sessionId!, turn.id);
        this.turns.update((all) => ({ ...all, [sessionId!]: [...(all[sessionId!] ?? []), turn] }));
        this.setError(sessionId!, "");
        if (this.globalError()) this.globalError.set("");
        this.clearRetry(sessionId!);
        this.startRate(sessionId!);
        this.setRunning(sessionId!, true);
        break;
      }
      case "TurnComplete": {
        const wasRunning = this.running()[sessionId!] === true || this.currentTurn(sessionId!)?.status === "running";
        this.finishTurn(sessionId!, "done", data.duration_ms, data.stats, data.finish_reason);
        if (!this.isSnapshotBatch && sessionId === this.current() && this.gitStatus() !== null) {
          this.refreshGitStatus();
        }
        if (!this.isSnapshotBatch && wasRunning && !this.sessionChannelId(sessionId!)) {
          if (!this.isActivelyViewingSession(sessionId!)) {
            this.markSessionUnread(sessionId!);
          }
          if (!this.appForeground()) {
            const name = this.sessionDisplayName(sessionId!);
            const preview = this.latestAssistantPreview(sessionId!) || t("notifications.turn_done.body");
            this.notifications.notify(
              { kind: "session", sessionId: sessionId! },
              {
                title: t("notifications.turn_done.title", { name }),
                body: preview,
              },
            );
          }
        }
        break;
      }
      case "TurnAborted":
        if (this.optimisticUser()?.sessionId === sessionId) {
          this.optimisticUser.set(null);
        }
        this.finishTurn(sessionId!, "stopped");
        break;
      case "TurnFileChanges":
        this.updateTurn(sessionId!, { changes: data.files ?? [] });
        if (!this.isSnapshotBatch && sessionId === this.current() && this.gitStatus() !== null) {
          this.refreshGitStatus();
        }
        break;
      case "ContextUsage":
        this.clearRetry(sessionId!);
        this.contextUsage.update((all) => ({
          ...all,
          [sessionId!]: {
            used: data.used,
            total: data.total,
            cacheRead: data.cache_read_total ?? 0,
            input: data.input_total ?? 0,
            output: data.output_total ?? 0,
            steps: data.steps_total ?? 0,
            decodeMs: data.decode_ms_total ?? 0,
            recentOutput: data.recent_output ?? 0,
            recentDecodeMs: data.recent_decode_ms ?? 0,
            recentTtftMs: data.recent_ttft_ms ?? 0,
          },
        }));
        break;
      case "ContextBreakdownChanged":
        this.contextBreakdowns.update((all) => ({ ...all, [sessionId!]: data.breakdown }));
        break;
      case "FileChanged":
        this.sessionChanges.update((all) => ({
          ...all,
          [sessionId!]: {
            ...(all[sessionId!] ?? {}),
            [data.path]: {
              path: data.path,
              unified_diff: data.unified_diff,
              additions: data.additions,
              deletions: data.deletions,
            },
          },
        }));
        break;
      case "TodoListChanged":
        this.todos.update((all) => ({ ...all, [sessionId!]: data.items ?? [] }));
        break;
      case "JobListChanged":
        this.jobs.update((all) => ({ ...all, [sessionId!]: data.tasks ?? [] }));
        break;
      case "RetryStatus":
        this.retrying.update((all) => ({
          ...all,
          [sessionId!]: data.status
            ? { ...data.status, started_at_ms: Date.now(), retrying_now: false }
            : null,
        }));
        break;
      case "HookStatus":
        this.hookRunning.update((all) => ({
          ...all,
          [sessionId!]: data.state === "running" ? { event: data.hook_event, label: data.label } : null,
        }));
        break;
      case "HookRunFinished":
        this.updateTurn(sessionId!, {
          hooks: [...(this.currentTurn(sessionId!)?.hooks ?? []), {
            id: `hook-${++generatedId}`,
            hook_event: data.hook_event,
            label: data.label,
            source: data.source,
            duration_ms: data.duration_ms,
            state: data.state,
            reason: data.reason,
          }],
        });
        break;
      case "ProjectHooksPending":
        this.projectHooks.update((all) => ({
          ...all,
          [sessionId!]: { path: data.path, count: data.count },
        }));
        break;
      case "ProjectHooksTrusted":
        this.projectHooks.update((all) => ({ ...all, [sessionId!]: null }));
        break;
      case "FileSearchResults":
        this.fileSearchResults.set({ query: data.query, results: data.results ?? [] });
        break;
      case "Error":
        if (sessionId) {
          if (this.loadingSessionId() === sessionId) {
            this.clearLoadingSession();
          }
          if (this.optimisticUser()?.sessionId === sessionId) {
            this.optimisticUser.set(null);
          }
          const message = errorMessage(data.error);
          const wasRunning = this.running()[sessionId] === true || this.currentTurn(sessionId)?.status === "running";
          if (data.fatal !== false) {
            this.finishTurn(sessionId, "stopped");
            const hadItems = (this.items()[sessionId] ?? []).length > 0;
            this.addNote(sessionId, message, true);
            if (!hadItems) {
              this.setError(sessionId, message);
            } else {
              this.setError(sessionId, "");
            }
            if (!this.isSnapshotBatch && wasRunning) {
              if (!this.isActivelyViewingSession(sessionId)) {
                this.markSessionUnread(sessionId);
              }
              if (!this.appForeground()) {
                const name = this.sessionDisplayName(sessionId);
                this.notifications.notify(
                  { kind: "session", sessionId },
                  {
                    title: t("notifications.turn_error.title", { name }),
                    body: message,
                    critical: true,
                  },
                );
              }
            }
          } else {
            this.setError(sessionId, message);
          }
        } else {
          if (this.loadingSessionId() !== null) {
            this.clearLoadingSession();
          }
          const pending = this.pendingSubmission;
          if (pending && this.optimisticUser()?.sessionId === null) {
            this.pendingSubmission = null;
            batch(() => {
              this.optimisticUser.set(null);
              this.draft.set(pending.text);
              this.draftFiles.set([...pending.files]);
              this.draftSkills.set([...pending.skills]);
              this.draftImages.set(pending.images.map((image) => composerImage(image)));
            });
          } else if (this.optimisticUser()?.sessionId === null) {
            this.optimisticUser.set(null);
          }
          this.globalError.set(errorMessage(data.error));
        }
        break;
      case "BridgeError":
        this.globalError.set(data.detail);
        break;
    }
  }

  private updateQueue(sessionId: string, changes: Partial<QueueState>): void {
    this.queues.update((all) => ({
      ...all,
      [sessionId]: { ...(all[sessionId] ?? EMPTY_QUEUE), ...changes },
    }));
  }

  private updateConfigurationFor(
    sessionId: string,
    changes: Partial<SessionConfiguration>,
  ): void {
    this.configurations.update((all) => ({
      ...all,
      [sessionId]: { ...(all[sessionId] ?? this.heroConfiguration()), ...changes },
    }));
  }

  private currentTurn(sessionId: string): TurnState | undefined {
    const turns = this.turns()[sessionId] ?? [];
    const activeId = this.activeTurns.get(sessionId);
    return turns.find((turn) => turn.id === activeId) ?? turns[turns.length - 1];
  }

  private updateTurn(sessionId: string, changes: Partial<TurnState>): void {
    const activeId = this.activeTurns.get(sessionId);
    this.turns.update((all) => {
      const turns = [...(all[sessionId] ?? [])];
      const index = activeId
        ? turns.findIndex((turn) => turn.id === activeId)
        : turns.length - 1;
      if (index < 0) return all;
      turns[index] = { ...turns[index], ...changes };
      return { ...all, [sessionId]: turns };
    });
  }

  private finishTurn(
    sessionId: string,
    status: "done" | "stopped",
    durationMs?: number,
    stats?: TurnState["stats"],
    finishReason?: TurnState["finishReason"],
  ): void {
    const turn = this.currentTurn(sessionId);
    if (turn?.status === "running") {
      this.updateTurn(sessionId, {
        status,
        durationMs: durationMs ?? Math.max(0, Date.now() - turn.startedAt),
        stats,
        finishReason,
      });
    }
    this.setRunning(sessionId, false);
    this.clearRetry(sessionId);
    this.hookRunning.update((all) => ({ ...all, [sessionId]: null }));
    this.approvals.update((all) => ({ ...all, [sessionId]: [] }));
    this.questions.update((all) => ({ ...all, [sessionId]: null }));
    this.updateItems(sessionId, (items) => AgentStore.settleStreamingReasoning(items).map((item) => {
      if (item.kind === "tool" && item.approvalPending) return { ...item, approvalPending: false };
      return item;
    }));
  }

  private clearRetry(sessionId: string): void {
    if (!this.retrying()[sessionId]) return;
    this.retrying.update((all) => ({ ...all, [sessionId]: null }));
  }

  private static settleStreamingReasoning(items: ChatItem[]): ChatItem[] {
    const now = Date.now();
    let changed = false;
    const next = items.map((item) => {
      if (item.kind !== "reasoning" || !item.streaming) return item;
      changed = true;
      const replay = item.turnId?.startsWith("replay-") ?? false;
      const durationMs = !replay && item.startedAtMs !== undefined
        ? Math.max(0, now - item.startedAtMs)
        : undefined;
      return { ...item, streaming: false, durationMs };
    });
    return changed ? next : items;
  }

  private flushPendingTextDeltas(): void {
    const MAX_LIVE_TOOL_OUTPUT = 64 * 1024;
    if (this.textDeltaTimer !== null) {
      clearTimeout(this.textDeltaTimer);
      this.textDeltaTimer = null;
    }
    if (this.pendingTextDeltas.size === 0) return;
    const batch = [...this.pendingTextDeltas.values()];
    this.pendingTextDeltas.clear();
    type ItemDelta = { text?: string; detail?: string; output?: string };
    const appendField = (map: Map<string, ItemDelta>, itemId: string, field: "text" | "detail" | "output", chunk: string) => {
      let current = map.get(itemId);
      if (!current) {
        current = {};
        map.set(itemId, current);
      }
      current[field] = (current[field] ?? "") + chunk;
    };
    const applyItemDeltas = (items: ChatItem[], deltas: Map<string, ItemDelta>): ChatItem[] | null => {
      let updated: ChatItem[] | null = null;
      for (let index = items.length - 1; index >= 0; index -= 1) {
        const item = items[index];
        const delta = deltas.get(item.id);
        if (!delta) continue;
        if (delta.text && (item.kind === "reasoning" || item.kind === "markdown")) {
          if (!updated) updated = [...items];
          updated[index] = { ...item, text: item.text + delta.text, streaming: true };
        } else if ((delta.detail || delta.output) && item.kind === "tool") {
          if (!updated) updated = [...items];
          let nextOutput = delta.output ? item.output + delta.output : item.output;
          if (nextOutput.length > MAX_LIVE_TOOL_OUTPUT) {
            nextOutput = nextOutput.slice(nextOutput.length - MAX_LIVE_TOOL_OUTPUT);
          }
          updated[index] = {
            ...item,
            detail: delta.detail ? item.detail + delta.detail : item.detail,
            output: nextOutput,
          };
        }
      }
      return updated;
    };
    const rootBySession = new Map<string, Map<string, ItemDelta>>();
    const subByKey = new Map<string, { runId: string | null; deltas: Map<string, ItemDelta> }>();
    for (const entry of batch) {
      const appended = entry.chunks.join("");
      if (!appended) continue;
      if (entry.agentId) {
        const key = `${entry.sessionId}:${entry.agentId}`;
        let group = subByKey.get(key);
        if (!group) {
          group = { runId: entry.runId, deltas: new Map() };
          subByKey.set(key, group);
        }
        if (entry.runId) group.runId = entry.runId;
        appendField(group.deltas, entry.itemId, entry.field, appended);
      } else {
        let deltas = rootBySession.get(entry.sessionId);
        if (!deltas) {
          deltas = new Map();
          rootBySession.set(entry.sessionId, deltas);
        }
        appendField(deltas, entry.itemId, entry.field, appended);
      }
    }
    if (rootBySession.size > 0) {
      this.items.update((all) => {
        let nextAll = all;
        for (const [sid, deltas] of rootBySession) {
          const items = all[sid];
          if (!items || items.length === 0) continue;
          const updated = applyItemDeltas(items, deltas);
          if (updated) {
            if (nextAll === all) nextAll = { ...all };
            nextAll[sid] = updated;
          }
        }
        return nextAll;
      });
    }
    if (subByKey.size > 0) {
      this.subagents.update((all) => {
        let nextAll = all;
        for (const [key, group] of subByKey) {
          const previous = all[key];
          if (!previous || (group.runId && previous.runId && previous.runId !== group.runId)) continue;
          const updated = applyItemDeltas(previous.items, group.deltas);
          if (updated) {
            if (nextAll === all) nextAll = { ...all };
            nextAll[key] = { ...previous, items: updated };
          }
        }
        return nextAll;
      });
    }
  }

  private upsertConversationItems(items: ChatItem[], next: ChatItem): ChatItem[] {
    const index = items.findIndex((item) => item.id === next.id);
    if (index < 0) return [...items, next];
    const merged = [...items];
    merged[index] = this.mergeConversationItem(items[index], next);
    return merged;
  }

  private mergeConversationSnapshot(snapshot: ChatItem[], live: ChatItem[]): ChatItem[] {
    const liveById = new Map(live.map((item) => [item.id, item]));
    const snapshotIds = new Set(snapshot.map((item) => item.id));
    const merged = snapshot.map((item) => {
      const current = liveById.get(item.id);
      return current ? this.mergeConversationItem(current, item) : item;
    });
    for (const item of live) {
      if (!snapshotIds.has(item.id)) merged.push(item);
    }
    return merged;
  }

  private mergeConversationItem(previous: ChatItem, next: ChatItem): ChatItem {
    if (previous.kind === "tool" && next.kind === "tool") {
      return {
        ...previous,
        ...next,
        summary: next.summary.length >= previous.summary.length ? next.summary : previous.summary,
        output: next.output || previous.output,
        detail: next.detail || previous.detail,
        edit: next.edit ?? previous.edit,
        imageNums: (next.imageNums?.length ?? 0) > 0 ? next.imageNums : previous.imageNums,
        // A terminal row never regresses; otherwise the real transition wins
        // (an input card becomes the executing card, then done).
        status: previous.status === "done" || previous.status === "error" || previous.status === "stopped"
          ? previous.status
          : next.status,
      };
    }
    if (
      (previous.kind === "markdown" || previous.kind === "reasoning")
      && previous.kind === next.kind
    ) {
      return {
        ...previous,
        ...next,
        text: next.text.length >= previous.text.length ? next.text : previous.text,
        sources: (next.sources?.length ?? 0) > 0 ? next.sources : previous.sources,
        durationMs: next.durationMs ?? previous.durationMs,
      };
    }
    if (previous.kind === "user" && next.kind === "user") {
      return {
        ...previous,
        ...next,
        text: next.text.length >= previous.text.length ? next.text : previous.text,
        sentAtMs: next.sentAtMs || previous.sentAtMs,
      };
    }
    return { ...previous, ...next } as ChatItem;
  }

  private startRate(sessionId: string): void {
    this.rateSession = sessionId;
    this.rateStartedAt = Date.now();
    this.rateCharacters = 0;
    this.rateRenderedAt = 0;
    this.outputRate.update((all) => ({ ...all, [sessionId]: 0 }));
  }

  private addNote(sessionId: string, text: string, error: boolean, extra: Partial<NoteItem> = {}): void {
    this.updateItems(sessionId, (items) => [
      ...items,
      { kind: "note", id: `note-${++generatedId}`, text, error, ...extra } satisfies NoteItem,
    ]);
  }

  private updateItems(
    sessionId: string,
    update: (items: ChatItem[]) => ChatItem[],
  ): void {
    this.items.update((all) => ({
      ...all,
      [sessionId]: update(all[sessionId] ?? []),
    }));
  }

  private setRunning(sessionId: string, value: boolean): void {
    this.running.update((all) => ({ ...all, [sessionId]: value }));
  }

  private setError(sessionId: string, message: string): void {
    this.errors.update((all) => ({ ...all, [sessionId]: message }));
  }

  async refreshRelayStatus(): Promise<RelayConnectionStatus | null> {
    try {
      const status = await this.agent.relayStatus();
      this.relayStatus.set(status);
      if (status.configured) {
        await this.refreshRelayDevices();
      } else {
        this.relayDevices.set([]);
      }
      return status;
    } catch {
      return null;
    }
  }

  async refreshRelayDevices(): Promise<RelayDeviceInfo[]> {
    try {
      const devices = await this.agent.relayDevices();
      this.relayDevices.set(devices);
      return devices;
    } catch (error) {
      this.relayError.set(errorMessage(error));
      return [];
    }
  }

  async relayRegister(
    relayUrl: string,
    username: string,
    password: string,
    deviceName?: string,
  ): Promise<boolean> {
    this.relayBusy.set(true);
    this.relayError.set("");
    try {
      const status = await this.agent.relayRegister(relayUrl, username, password, deviceName);
      this.relayStatus.set(status);
      await this.refreshRelayDevices();
      setTimeout(() => void this.refreshRelayStatus(), 1200);
      return true;
    } catch (error) {
      this.relayError.set(errorMessage(error));
      return false;
    } finally {
      this.relayBusy.set(false);
    }
  }

  async relayLogin(
    relayUrl: string,
    username: string,
    password: string,
    deviceName?: string,
  ): Promise<boolean> {
    this.relayBusy.set(true);
    this.relayError.set("");
    try {
      const status = await this.agent.relayLogin(relayUrl, username, password, deviceName);
      this.relayStatus.set(status);
      await this.refreshRelayDevices();
      setTimeout(() => void this.refreshRelayStatus(), 1200);
      return true;
    } catch (error) {
      this.relayError.set(errorMessage(error));
      return false;
    } finally {
      this.relayBusy.set(false);
    }
  }

  async relayProviders(relayUrl: string): Promise<RelayAuthProviders | null> {
    try {
      return await this.agent.relayProviders(relayUrl);
    } catch {
      return null;
    }
  }

  async relayDeviceStart(relayUrl: string, deviceName?: string): Promise<DeviceCodeStartResponse | null> {
    this.relayBusy.set(true);
    this.relayError.set("");
    try {
      return await this.agent.relayDeviceStart(relayUrl, deviceName);
    } catch (error) {
      this.relayError.set(errorMessage(error));
      return null;
    } finally {
      this.relayBusy.set(false);
    }
  }

  async relayDevicePoll(
    relayUrl: string,
    deviceCode: string,
    deviceName?: string,
  ): Promise<DeviceCodePollResult | null> {
    this.relayBusy.set(true);
    this.relayError.set("");
    try {
      const res = await this.agent.relayDevicePoll(relayUrl, deviceCode, deviceName);
      if (res.status === "approved") {
        if (res.relay) this.relayStatus.set(res.relay);
        await this.refreshRelayDevices();
        setTimeout(() => void this.refreshRelayStatus(), 1200);
      }
      return res;
    } catch (error) {
      this.relayError.set(errorMessage(error));
      return null;
    } finally {
      this.relayBusy.set(false);
    }
  }

  async relayApproveCode(userCode: string): Promise<boolean> {
    this.relayBusy.set(true);
    this.relayError.set("");
    try {
      await this.agent.relayApproveCode(userCode);
      setTimeout(() => void this.refreshRelayDevices(), 1200);
      return true;
    } catch (error) {
      this.relayError.set(errorMessage(error));
      return false;
    } finally {
      this.relayBusy.set(false);
    }
  }

  async relayLogout(): Promise<void> {
    this.relayBusy.set(true);
    this.relayError.set("");
    try {
      if (this.activeDevice() !== null) {
        await this.selectDevice(null);
      }
      const status = await this.agent.relayLogout();
      this.relayStatus.set(status);
      this.relayDevices.set([]);
    } catch (error) {
      this.relayError.set(errorMessage(error));
    } finally {
      this.relayBusy.set(false);
    }
  }

  async relayRevokeDevice(deviceId: string): Promise<void> {
    this.relayBusy.set(true);
    this.relayError.set("");
    try {
      if (this.activeDevice()?.device_id === deviceId) {
        await this.selectDevice(null);
      }
      await this.agent.relayRevokeDevice(deviceId);
      await this.refreshRelayStatus();
    } catch (error) {
      this.relayError.set(errorMessage(error));
    } finally {
      this.relayBusy.set(false);
    }
  }

  async selectDevice(device: RelayDeviceInfo | null): Promise<void> {
    const status = this.relayStatus();
    const isSelf = device !== null && status?.device_id === device.device_id;
    const nextRemote = device !== null && !isSelf ? device : null;
    if (nextRemote === null && this.activeDevice() === null) return;
    if (nextRemote !== null && this.activeDevice()?.device_id === nextRemote.device_id) return;

    this.switchingDevice.set(true);
    this.relayError.set("");
    try {
      if (nextRemote && (!status?.relay_url || !status?.session_token)) {
        throw new Error("relay session token unavailable");
      }
      batch(() => {
        this.autoOpen = true;
        this.pendingSubmission = null;
        this.optimisticUser.set(null);
        this.clearLoadingSession();
        this.bubbleLaunches.clear();
        this.rowKeyAliases.clear();
        this.pendingOpenSessionId = null;
        this.pendingNewSessions = [];
        this.activeTurns.clear();
        this.configuredSessions.clear();
        this.current.set(null);
        this.heroCwd.set(null);
        this.heroRemoteDeviceId.set(null);
        this.cwd.set(".");
        this.localCwd.set("");
        this.remoteDeviceId.set(null);
        this.currentTitle.set(t("store.new_task"));
        this.currentModel.set("");
        this.sessions.set([]);
        this.workspaces.set([]);
        this.bots.set([]);
        this.items.set({});
        this.turns.set({});
        this.running.set({});
        this.approvals.set({});
        this.questions.set({});
        this.queues.set({});
        this.configurations.set({});
        this.errors.set({});
        this.contextUsage.set({});
        this.contextBreakdowns.set({});
        this.todos.set({});
        this.jobs.set({});
        this.sessionChanges.set({});
        this.retrying.set({});
        this.hookRunning.set({});
        this.projectHooks.set({});
        this.subagents.set({});
        this.gitStatus.set(null);
        this.gitDiff.set(null);
        this.gitBranches.set([]);
        this.gitPrStatusSeq += 1;
        this.gitPrStatus.set(null);
        this.gitActionError.set("");
        this.gitActionNotice.set("");
        this.worktrees.set([]);
        this.pluginGeneration = 0;
        this.pluginPackages.set([]);
        this.pluginConflicts.set([]);
        this.pluginRuntimeContributions.set({});
        this.pluginRuntime.set({});
        this.globalError.set("");
        this.activeDevice.set(nextRemote);
      });
      await this.agent.switchTarget(
        nextRemote
          ? {
              kind: "remote",
              relayUrl: status!.relay_url!,
              sessionToken: status!.session_token!,
              deviceId: nextRemote.device_id,
              deviceName: nextRemote.name,
            }
          : { kind: "local" },
      );
      this.refreshSandboxStatus();
      this.refreshPluginMarketplaces();
      this.syncPlugins();
    } catch (error) {
      this.relayError.set(errorMessage(error));
      this.activeDevice.set(null);
      await this.agent.switchTarget({ kind: "local" }).catch(() => {});
    } finally {
      this.switchingDevice.set(false);
    }
  }

  private scheduleRemoteDevicePoll(): void {
    const hasPending = this.remoteDevices().some((device) =>
      device.status === "connecting" ||
      device.status === "downloading" ||
      device.status === "uploading" ||
      device.status === "verifying",
    );
    if (!hasPending) {
      if (this.remoteDevicePollTimer) {
        clearTimeout(this.remoteDevicePollTimer);
        this.remoteDevicePollTimer = null;
      }
      return;
    }
    if (this.remoteDevicePollTimer) return;
    this.remoteDevicePollTimer = setTimeout(() => {
      this.remoteDevicePollTimer = null;
      void this.refreshRemoteDevices(true);
    }, 350);
  }

  async refreshRemoteDevices(silent = false): Promise<RemoteDeviceRecord[]> {
    if (!silent) this.remoteDevicesError.set("");
    try {
      const list = await this.agent.listRemoteDevices();
      this.remoteDevices.set(list);
      this.scheduleRemoteDevicePoll();
      return list;
    } catch (error) {
      if (!silent) this.remoteDevicesError.set(errorMessage(error));
      return this.remoteDevices();
    }
  }

  async discoverRemoteDevices(): Promise<RemoteDiscoveryResult> {
    try {
      const result = await this.agent.discoverRemoteDevices();
      this.remoteDiscovery.set(result);
      return result;
    } catch {
      return this.remoteDiscovery();
    }
  }

  async addRemoteDevice(input: RemoteDeviceInput): Promise<RemoteDeviceRecord | null> {
    this.remoteDevicesBusy.set(true);
    this.remoteDevicesError.set("");
    try {
      const created = await this.agent.addRemoteDevice(input);
      this.remoteDevices.update((prev) => [...prev.filter((d) => d.id !== created.id), created]);
      this.scheduleRemoteDevicePoll();
      return created;
    } catch (error) {
      this.remoteDevicesError.set(errorMessage(error));
      return null;
    } finally {
      this.remoteDevicesBusy.set(false);
    }
  }

  async updateRemoteDevice(input: RemoteDeviceInput): Promise<RemoteDeviceRecord | null> {
    this.remoteDevicesBusy.set(true);
    this.remoteDevicesError.set("");
    try {
      const updated = await this.agent.updateRemoteDevice(input);
      this.remoteDevices.update((prev) => prev.map((d) => (d.id === updated.id ? updated : d)));
      this.scheduleRemoteDevicePoll();
      return updated;
    } catch (error) {
      this.remoteDevicesError.set(errorMessage(error));
      return null;
    } finally {
      this.remoteDevicesBusy.set(false);
    }
  }

  async deleteRemoteDevice(id: string): Promise<boolean> {
    this.remoteDevicesBusy.set(true);
    this.remoteDevicesError.set("");
    try {
      const removed = await this.agent.deleteRemoteDevice(id);
      if (removed) {
        this.remoteDevices.update((prev) => prev.filter((d) => d.id !== id));
      }
      return removed;
    } catch (error) {
      this.remoteDevicesError.set(errorMessage(error));
      return false;
    } finally {
      this.remoteDevicesBusy.set(false);
    }
  }

  async connectRemoteDevice(id: string): Promise<RemoteDeviceRecord | null> {
    this.remoteDevicesError.set("");
    try {
      const updated = await this.agent.connectRemoteDevice(id);
      this.remoteDevices.update((prev) => prev.map((d) => (d.id === updated.id ? updated : d)));
      this.scheduleRemoteDevicePoll();
      return updated;
    } catch (error) {
      this.remoteDevicesError.set(errorMessage(error));
      return null;
    }
  }
}

export function formatApprovalDangerWarning(dangerKey?: string | null): string | null {
  const reasons: Record<string, MessageKey> = {
    fork_bomb: "approval.danger.fork_bomb",
    rm_rf_root: "approval.danger.rm_rf_root",
    disk_format: "approval.danger.disk_format",
    dd_block: "approval.danger.dd_block",
    shutdown: "approval.danger.shutdown",
    chmod_root: "approval.danger.chmod_root",
    chmod_world_writable: "approval.danger.chmod_world_writable",
    pipe_to_shell: "approval.danger.pipe_to_shell",
    git_force_push: "approval.danger.git_force_push",
    dynamic_command: "approval.danger.dynamic_command",
  };
  return dangerKey && reasons[dangerKey]
    ? t("approval.danger.prefix", { reason: t(reasons[dangerKey]) })
    : null;
}

export function formatDiskBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let idx = 0;
  while (value >= 1024 && idx < units.length - 1) {
    value /= 1024;
    idx += 1;
  }
  const formatted = idx === 0 ? `${Math.round(value)}` : value >= 10 ? value.toFixed(1) : value.toFixed(2);
  return `${formatted} ${units[idx]}`;
}

export function formatPrCiFailureMarkdown(report: GitPrFailedLogs): string {
  const lines: string[] = [
    `### GitHub PR #${report.prNumber} CI Failure Report`,
    `PR: ${report.prTitle || `#${report.prNumber}`}${report.prUrl ? ` (${report.prUrl})` : ""}`,
    "",
    "Please diagnose the failing CI checks below, fix the root cause in this branch, and verify locally:",
    "",
  ];
  for (const check of report.failedChecks) {
    const label = check.workflow ? `${check.workflow} / ${check.name}` : check.name;
    lines.push(`#### ${label} (\`${check.state}\`)`);
    if (check.link) {
      lines.push(`Link: ${check.link}`);
    }
    if (check.logTail && check.logTail.trim().length > 0) {
      lines.push("```text", check.logTail.trim(), "```");
    } else if (check.logError && check.logError.trim().length > 0) {
      lines.push(`Log unavailable: ${check.logError.trim()}`);
    }
    lines.push("");
  }
  if (report.truncated) {
    lines.push("_Note: Additional failed CI logs were truncated to fit the context budget._");
  }
  return lines.join("\n").trim();
}
