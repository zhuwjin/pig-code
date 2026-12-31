export type Payload = Record<string, any>;

export interface BotCapabilities {
  session_dispatch: boolean;
  control_plane: boolean;
  mcp: boolean;
  skills: boolean;
  network: boolean;
  browser: boolean;
  desktop?: boolean;
  subagents: boolean;
}

export type BotSkillMode = "all" | "selected" | "own_only";
export type BotMcpMode = "all" | "selected";

export interface BotSkillInfo {
  bot_id: string;
  name: string;
  dir_name: string;
  path: string;
  description: string;
  when_to_use?: string | null;
  enabled: boolean;
  has_frontmatter: boolean;
  markdown: string;
}

export interface BotProfile {
  bot_id: string;
  name: string;
  avatar?: string | null;
  description: string;
  system_prompt: string;
  provider_id?: string | null;
  model_id?: string | null;
  reasoning_level?: string | null;
  allowed_folders?: string[];
  capabilities: BotCapabilities;
  skill_mode?: BotSkillMode;
  allowed_skills?: string[];
  mcp_mode?: BotMcpMode;
  allowed_mcp_servers?: string[];
  builtin: boolean;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface BotMemoryBudget {
  lines: number;
  max_lines: number;
  bytes: number;
  max_bytes: number;
  omitted_lines: number;
  expired_entries: number;
  over_budget: boolean;
}

export interface BotMemoryFile {
  path: string;
  content: string;
  updated_at_ms: number;
  deleted?: boolean;
}

export interface BotMemoryInspection {
  bot_id: string;
  budget: BotMemoryBudget;
  files: BotMemoryFile[];
}

export interface BotMemorySaveResult {
  redacted_count: number;
  archived_entries: number;
  budget: BotMemoryBudget;
}

export type RoutineSchedule =
  | { kind: "cron"; expression: string }
  | { kind: "interval"; every_secs: number }
  | { kind: "once"; run_at_ms: number }
  | { kind: "webhook"; secret_token: string };

export type RoutineChannel = "alongside" | "in_chat";

export type RoutineRunStatus =
  | "running"
  | "succeeded"
  | "quiet"
  | "skipped_precheck"
  | "failed"
  | "timed_out"
  | "cancelled";

export interface Routine {
  routine_id: string;
  name: string;
  prompt: string;
  bot_id?: string | null;
  cwd?: string | null;
  team_channel_id?: string | null;
  team_thread_id?: string | null;
  target_session_id?: string | null;
  schedule: RoutineSchedule;
  channel: RoutineChannel;
  precheck_command?: string | null;
  provider_id?: string | null;
  model_id?: string | null;
  reasoning_level?: string | null;
  quiet_when_no_update: boolean;
  approval_timeout_secs: number;
  expires_at_ms?: number | null;
  enabled: boolean;
  next_run_at_ms?: number | null;
  last_run_at_ms?: number | null;
  last_status?: RoutineRunStatus | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface RoutineRun {
  run_id: string;
  routine_id: string;
  trigger: string;
  delivery_id?: string | null;
  session_id?: string | null;
  status: RoutineRunStatus;
  quiet: boolean;
  summary: string;
  error?: string | null;
  precheck_exit_code?: number | null;
  delivered_message_id?: string | null;
  started_at_ms: number;
  ended_at_ms?: number | null;
}

export interface SessionMeta {
  id: string;
  title: string;
  cwd: string;
  created_at: number;
  updated_at: number;
  pinned: boolean;
  archived: boolean;
  provider_id?: string | null;
  model_id?: string | null;
  reasoning_level?: string | null;
  permissions?: PermissionSettings;
  bot_id?: string | null;
  global?: boolean;
  remote_device_id?: string | null;
  channel_id?: string | null;
  worktree_repo_root?: string | null;
  worktree_branch?: string | null;
}

export interface WorkspaceMeta {
  path: string;
  added_at: number;
  alias?: string | null;
  hidden: boolean;
  remote_device_id?: string | null;
}

export interface SessionContentHit {
  session_id: string;
  before: string;
  hit: string;
  after: string;
}

export interface EditDiff {
  path: string;
  unified_diff: string;
  additions: number;
  deletions: number;
}

export interface GitFileChange {
  path: string;
  additions: number;
  deletions: number;
  status: string;
}

export interface GitStatusSnapshot {
  cwd: string;
  is_git: boolean;
  branch?: string | null;
  upstream?: string | null;
  ahead?: number;
  behind?: number;
  unstaged: GitFileChange[];
  staged: GitFileChange[];
}

export interface GitDiffSnapshot {
  cwd: string;
  path: string;
  staged: boolean;
  diff: string;
  note?: "Truncated" | "TooLarge" | "Binary" | null;
  old_content?: string | null;
  new_content?: string | null;
}

export interface GitCommitInfo {
  sha: string;
  subject: string;
  timestamp: number;
}

export interface GitPushResult {
  branch: string;
  upstream: string;
  summary: string;
}

export interface GitSyncResult {
  branch?: string | null;
  upstream?: string | null;
  ahead: number;
  behind: number;
  summary: string;
}

export interface GitPrDraft {
  headBranch: string;
  baseBranch: string;
  title: string;
  body: string;
  hasUpstream: boolean;
  aheadOfBase: number;
  baseBranches: string[];
}

export interface GitPrStatus {
  number: number;
  title: string;
  url: string;
  state: string;
  isDraft: boolean;
  checksPassed: number;
  checksFailed: number;
  checksPending: number;
  checksTotal: number;
}

export interface GitPrFailedCheck {
  name: string;
  workflow?: string | null;
  state: string;
  link?: string | null;
  runId?: string | number | null;
  jobId?: string | number | null;
  logTail?: string | null;
  logError?: string | null;
}

export interface GitPrFailedLogs {
  prNumber: number;
  prTitle: string;
  prUrl: string;
  failedChecks: GitPrFailedCheck[];
  truncated: boolean;
}

export interface ManagedWorktree {
  id: string;
  repo_root: string;
  repo_name: string;
  worktree_path: string;
  branch: string;
  base_branch: string;
  base_sha: string;
  created_at_ms: number;
  session_id?: string | null;
  bot_id?: string | null;
}

export interface WorktreeStatus {
  worktree: ManagedWorktree;
  exists: boolean;
  commits_ahead: number;
  dirty_files: number;
  diff_files: GitFileChange[];
  disk_bytes?: number;
  merged_into_base?: boolean;
}

export interface WorktreePruneResult {
  removed_ids: string[];
  reclaimed_bytes: number;
  skipped_dirty_ids: string[];
  skipped_unmerged_ids: string[];
  skipped_active_ids?: string[];
  skipped_errors?: string[];
}

export interface WorktreeMergeResult {
  id: string;
  merged_branch: string;
  target_branch: string;
  removed_worktree: boolean;
  summary: string;
}

export interface WorktreeFileDiff {
  path: string;
  old_content?: string | null;
  new_content?: string | null;
  diff: string;
  note?: "Truncated" | "TooLarge" | "Binary" | null;
}

export interface PendingImage {
  bytes: number[];
  mime: string;
}

export interface ComposerImage extends PendingImage {
  id: string;
  preview: string;
}

export interface Source {
  url: string;
  title: string;
  snippet?: string | null;
  start_index?: number | null;
  end_index?: number | null;
}

export interface TurnUsageStats {
  input: number;
  cache_read: number;
  output: number;
  duration_ms: number;
  api_ms: number;
  ttft_ms: number;
  ttft_steps: number;
  api_steps: number;
  tool_ms: number;
  user_wait_ms: number;
  tool_exec_ms: number;
  tool_wall_ms: number;
  compact_ms: number;
  hook_ms: number;
  review_ms: number;
  overhead_ms: number;
  ended_at_ms: number;
}

export interface HookRun {
  id: string;
  hook_event: string;
  label: string;
  source?: unknown;
  duration_ms: number;
  state: "running" | "finished" | "failed" | "blocked";
  reason?: string | null;
}

export interface AgentCard {
  agent_id: string;
  run_id: string | null;
  profile: string;
  description: string;
  model: string;
  background: boolean;
  finished: boolean;
  finishedSeq?: number;
  live_note?: string | null;
}

export interface UserItem {
  kind: "user";
  id: string;
  text: string;
  files: string[];
  skills?: string[];
  imageNums: number[];
  sentAtMs: number;
}

export interface MarkdownItem {
  kind: "markdown" | "reasoning";
  id: string;
  text: string;
  streaming: boolean;
  turnId?: string;
  startedAtMs?: number;
  durationMs?: number;
  sources?: Source[];
}

export interface ToolItem {
  kind: "tool";
  id: string;
  tool: string;
  summary: string;
  detail: string;
  output: string;
  status: "input" | "running" | "done" | "error" | "stopped";
  turnId?: string;
  edit?: EditDiff | null;
  liveNote?: string | null;
  agents?: AgentCard[];
  approvalPending?: boolean;
  imageNums?: number[];
}

export type RightPanelRequest =
  | { kind: "changes"; key: string }
  | { kind: "context"; key: string }
  | { kind: "files"; key: string; cwd: string; remoteDeviceId?: string | null }
  | { kind: "file"; key: string; path: string; cwd: string; remoteDeviceId?: string | null; line?: number }
  | { kind: "subagent"; key: string; sessionId: string; agentId: string }
  | { kind: "task"; key: string; task: JobSummary }
  | { kind: "compact"; key: string; text: string }
  | { kind: "bot"; key: string; botId: string }
  | { kind: "team"; key: string; channelId: string }
  | { kind: "routines"; key: string; cwd: string }
  | { kind: "extension"; key: string; tabId: string };

export interface NoteItem {
  kind: "note";
  id: string;
  text: string;
  error: boolean;
  noteKind?: "plain" | "compacting" | "compacted" | "cleared";
  usedBefore?: number | null;
  usedAfter?: number | null;
  summary?: string | null;
}

export type NotificationStatus = "completed" | "failed" | "timed_out" | "killed" | "lost";

export type NotificationSource =
  | {
    kind: "background_job";
    task_id: string;
    job_kind: "shell" | "subagent";
    exit_code?: number | null;
    turns?: number | null;
    model?: string | null;
    agent_id?: string | null;
    record_path?: string | null;
  }
  | {
    kind: "dispatched_session";
    target_session_id: string;
    cwd?: string | null;
    worktree_branch?: string | null;
    worktree_repo_root?: string | null;
    additions?: number | null;
    deletions?: number | null;
    changed_files?: number | null;
  }
  | {
    kind: "dispatched_session_question";
    target_session_id: string;
    request_id: string;
    cwd?: string | null;
    worktree_branch?: string | null;
  }
  | {
    kind: "external";
    source_kind: string;
    source_id: string;
  };

export type NotificationOutput =
  | { type: "file"; path: string; bytes: number }
  | { type: "preview"; text: string; total_bytes: number; truncated: boolean };

export interface SessionNotification {
  id: string;
  source: NotificationSource;
  status: NotificationStatus;
  severity: "info" | "warning";
  description: string;
  title: string;
  body: string;
  duration_ms?: number | null;
  output?: NotificationOutput | null;
}

export interface NotificationItem {
  kind: "notification";
  id: string;
  notifications: SessionNotification[];
  sentAtMs: number;
}

export interface ExpertItem {
  kind: "expert";
  id: string;
  botId: string;
  botName: string;
  model?: string | null;
  text: string;
  sentAtMs: number;
}

export type ChatItem = UserItem | MarkdownItem | ToolItem | NoteItem | NotificationItem | ExpertItem;

export interface BotParticipation {
  id: string;
  bot_id: string;
  session_id: string;
  session_title: string;
  cwd: string;
  worktree_branch?: string | null;
  kind: "expert_mention" | "worktree_dispatch" | string;
  summary: string;
  updated_at_ms: number;
}

export interface ExpertStreamUpdate {
  session_id: string;
  bot_id: string;
  bot_name: string;
  model?: string | null;
  running: boolean;
  text: string;
  expert_session_id?: string | null;
  tool_status?: string | null;
}

export interface TurnState {
  id: string;
  status: "running" | "done" | "stopped";
  startedAt: number;
  durationMs?: number;
  stats?: TurnUsageStats | null;
  finishReason?: "stop" | "tool_calls" | "length" | "content_filter" | "pause" | null;
  changes: EditDiff[];
  hooks: HookRun[];
}

export type TodoStatus = "pending" | "in_progress" | "done";
export interface TodoItem {
  content: string;
  status: TodoStatus;
}

export type JobStatus = "queued" | "running" | "completed" | "failed" | "timed_out" | "killed" | "lost";
export interface JobSummary {
  id: string;
  kind: "shell" | "subagent";
  command: string;
  status: JobStatus;
  exit_code?: number | null;
  reason?: string | null;
  started_at_ms: number;
  ended_at_ms?: number | null;
  output_tail: string;
  agent_id?: string | null;
  spill_path?: string | null;
}

export interface ContextBreakdown {
  system: number;
  tools: number;
  messages: number;
}

export interface ContextUsage {
  used: number;
  total: number;
  cacheRead: number;
  input: number;
  output?: number;
  steps?: number;
  decodeMs?: number;
  recentOutput?: number;
  recentDecodeMs?: number;
  recentTtftMs?: number;
}

export interface PluginContextUsage {
  used: number;
  total: number;
  cacheReadTotal: number;
  inputTotal: number;
}

export interface PluginSessionStats {
  running: boolean;
  outputRate: number;
  turns: number;
  steps: number;
  output: number;
  decodeMs: number;
  apiMs: number;
  toolMs: number;
  ttftMs: number;
  ttftSteps: number;
  usage?: PluginContextUsage | null;
  breakdown?: ContextBreakdown | null;
}

export interface PluginTurnStats {
  id?: string | null;
  index: number;
  durationMs: number;
  stats?: TurnUsageStats | null;
}

export interface RetryStatus {
  attempt: number;
  max_attempts: number;
  delay_ms: number;
  reason: Payload;
  started_at_ms?: number;
  retrying_now?: boolean;
}

export interface ProjectHooksNotice {
  path: string;
  count: number;
}

/** UI view of a subagent conversation, built from the shared Conversation
 * snapshot/update wire; rendering uses the same ChatItem model as the root. */
export interface SubagentView {
  sessionId: string;
  agentId: string;
  runId?: string | null;
  title: string;
  subtitle: string;
  items: ChatItem[];
  running: boolean;
}

export type ApprovalDecision =
  | "Allow"
  | "ApprovedForSession"
  | "approved_for_project"
  | "Reject"
  | "DeferToUser"
  | "Abort";

export interface DispatchProvenance {
  assignment_id: string;
  origin_session_id: string;
  origin_bot_id?: string | null;
  origin_bot_name?: string | null;
  task_summary: string;
}

export interface DispatchSessionState {
  session_id: string;
  provenance?: DispatchProvenance | null;
  human_taken_over: boolean;
  awaiting_dispatcher_question_ids: string[];
  escalated_question_id?: string | null;
  escalated_reason?: string | null;
}

export interface PendingApproval {
  requestId: string;
  tool: string;
  detail: string;
  dangerKey?: string | null;
  requestedWriteRoots: string[];
  availableDecisions: ApprovalDecision[];
  dispatchProvenance?: DispatchProvenance | null;
}

export interface QuestionOption {
  label: string;
  description?: string | null;
}

export interface QuestionItem {
  question: string;
  header?: string | null;
  multi_select: boolean;
  options: QuestionOption[];
}

export interface PendingQuestion {
  requestId: string;
  questions: QuestionItem[];
  dispatchProvenance?: DispatchProvenance | null;
  awaitingDispatcher?: boolean;
  escalatedReason?: string | null;
}

export interface QueueItem {
  id: string;
  text: string;
  permissions?: PermissionSettings;
  skills?: string[];
  images?: PendingImage[];
}

export type QueuePauseReason = "stopped" | "error" | "restarted";
export type HeldDisposition = "clear_queue_and_send" | "keep_queue_and_send" | "cancel";

export interface QueueState {
  pending: QueueItem[];
  steer: QueueItem[];
  paused: QueuePauseReason | null;
  held: string | null;
}

export type SandboxMode = "read_only" | "workspace_write" | "danger_full_access";
export type ApprovalPolicy = "on_request" | "never";
export type ExecMode = "read-only" | "auto" | "guardian" | "full";
export type MessageDelivery = "queue" | "steer";

export interface PermissionSettings {
  sandbox: { mode: SandboxMode };
  approval: ApprovalPolicy;
  reviewer: "user" | "policy" | "agent";
}

export interface SessionConfiguration {
  providerId: string | null;
  modelId: string | null;
  reasoningLevel: string | null;
  permissions: PermissionSettings;
  planEnabled: boolean;
  botId?: string | null;
  global?: boolean;
  remoteDeviceId?: string | null;
}

export type ApiFormat = "OpenAiChat" | "AnthropicMessages" | "OpenAiResponses";
export type ProviderCredentialStatus = "not_required" | "configured" | "missing" | "unavailable";
export type ConnectionTestResult =
  | { result: "connected"; status: number }
  | { result: "timeout"; secs: number }
  | { result: "failed"; detail: string };

export interface ModelConfig {
  id: string;
  name?: string | null;
  icon?: string | null;
  enabled: boolean;
  context_window: number;
  max_output_tokens: number;
  input_image?: boolean;
  input_pdf?: boolean;
  reasoning_levels?: string[];
  default_reasoning_level?: string | null;
  reasoning_labels?: Record<string, string>;
  [key: string]: unknown;
}

export interface ModelPricing {
  input?: number | null;
  output?: number | null;
  cache_read?: number | null;
  cache_write?: number | null;
}

export interface ModelRegistryInfo {
  full_id: string;
  context?: number | null;
  input?: number | null;
  output?: number | null;
  reasoning: boolean;
  reasoning_levels: string[];
  input_modalities: string[];
  structured_output?: boolean | null;
  strict_tools?: boolean | null;
  pricing?: ModelPricing | null;
}

export type ProviderBillingMode = "api" | "plan" | "free";

export interface ProviderBillingConfig {
  mode: ProviderBillingMode;
  plan_name?: string | null;
  monthly_fee?: number | null;
  currency?: string | null;
  rate_multiplier?: number | null;
}

export interface ProviderConfig {
  id: string;
  name: string;
  base_url: string;
  requires_api_key?: boolean;
  api_format: ApiFormat;
  enabled: boolean;
  models: ModelConfig[];
  icon?: string | null;
  key_url?: string | null;
  billing?: ProviderBillingConfig;
  [key: string]: unknown;
}

export interface QuotaWindowSnapshot {
  label: string;
  used_percent: number;
  remaining?: number | null;
  limit?: number | null;
  reset_at?: string | null;
}

export interface ProviderQuotaSnapshot {
  provider: string;
  source: string;
  plan_name?: string | null;
  windows: QuotaWindowSnapshot[];
  balance_text?: string | null;
  updated_at_ms: number;
}

export interface UsageReportSummary {
  total_tokens: number;
  last_30_days_tokens: number;
  last_7_days_tokens: number;
  today_tokens: number;
  range_tokens: number;
  input_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  output_tokens: number;
  reasoning_tokens: number;
  request_count: number;
  error_count: number;
  avg_ttft_ms?: number | null;
  cache_hit_rate: number;
  api_estimated_usd: number;
  plan_equivalent_usd: number;
  api_tokens: number;
  plan_tokens: number;
  free_tokens: number;
  unpriced_tokens: number;
}

export interface DailyUsageRow {
  day: string;
  input_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  output_tokens: number;
  total_tokens: number;
  requests: number;
  api_estimated_usd: number;
  plan_equivalent_usd: number;
}

export interface ProviderUsageBreakdown {
  provider: string;
  billing_mode: ProviderBillingMode;
  plan_name?: string | null;
  monthly_fee?: number | null;
  currency?: string | null;
  tokens: number;
  input_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  output_tokens: number;
  requests: number;
  cache_hit_rate: number;
  estimated_usd: number;
  pricing_matched: boolean;
}

export interface ModelUsageBreakdown {
  provider: string;
  model: string;
  billing_mode: ProviderBillingMode;
  tokens: number;
  input_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  output_tokens: number;
  requests: number;
  cache_hit_rate: number;
  estimated_usd: number;
  pricing_matched: boolean;
}

export interface WorkspaceUsageBreakdown {
  workspace: string;
  tokens: number;
  requests: number;
  cache_hit_rate: number;
  api_estimated_usd: number;
  plan_equivalent_usd: number;
}

export interface BotUsageBreakdown {
  bot_id: string;
  bot_name: string;
  tokens: number;
  requests: number;
  api_estimated_usd: number;
  plan_equivalent_usd: number;
}

export interface UsageReport {
  summary: UsageReportSummary;
  daily: DailyUsageRow[];
  by_provider: ProviderUsageBreakdown[];
  by_model: ModelUsageBreakdown[];
  by_workspace: WorkspaceUsageBreakdown[];
  by_bot: BotUsageBreakdown[];
  quotas: ProviderQuotaSnapshot[];
  providers: string[];
  models: string[];
  workspaces: string[];
  pricing_loaded: boolean;
  pricing_updated_at?: number | null;
}

export interface UsageRequestLogIds {
  request_id?: string | null;
  trace_id?: string | null;
  response_id?: string | null;
  cf_ray?: string | null;
}

export interface UsageRequestLogRow {
  id?: number;
  session_id?: string;
  session_title?: string | null;
  source?: string;
  turn_id?: string | null;
  step?: number | null;
  agent_id?: string | null;
  background?: boolean;
  api_format?: string;
  started_at_ms: number;
  workspace?: string | null;
  provider: string;
  model: string;
  billing_mode: ProviderBillingMode;
  finish: string;
  error?: string | null;
  retry_count?: number;
  http_status?: number | null;
  ids: UsageRequestLogIds;
  usage_reported: boolean;
  input_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  output_tokens: number;
  reasoning_output_tokens?: number;
  used_tokens?: number;
  context_window?: number;
  cache_hit_rate?: number;
  duration_ms: number;
  ttft_ms?: number | null;
  estimated_usd?: number | null;
}

export interface UsageRequestLogPage {
  rows: UsageRequestLogRow[];
  total: number;
}

export interface UsageReportQueryParams {
  provider?: string | null;
  model?: string | null;
  workspace?: string | null;
  range_start_ms?: number;
  today_start_ms?: number;
  last_7_days_start_ms?: number;
  last_30_days_start_ms?: number;
  refresh_pricing?: boolean;
}

export interface UsageRequestLogQueryParams {
  provider?: string | null;
  model?: string | null;
  workspace?: string | null;
  session_id?: string | null;
  source?: string | null;
  status?: "ok" | "error" | null;
  search?: string | null;
  range_start_ms?: number;
  page?: number;
  page_size?: number;
}

export interface PluginCapabilityRequest {
  name: string;
  targets: string[];
}

export interface PluginMarketplaceFile {
  path: string;
  size: number;
  sha256: string;
}

export interface PluginUiExtensionTarget {
  id: string;
  api: string;
  feedUrl?: string | null;
  slots?: string[];
}

export interface PluginUiExtensions {
  desktop?: PluginUiExtensionTarget | null;
  mobile?: PluginUiExtensionTarget | null;
}

export interface PluginMarketplacePackage {
  id: string;
  name: string;
  version: string;
  directory: string;
  description: Record<string, string>;
  digest: string;
  files: PluginMarketplaceFile[];
  ui_extensions?: PluginUiExtensions;
}

export interface PluginMarketplaceCatalog {
  api_version: number;
  packages: PluginMarketplacePackage[];
}

export interface PluginMarketplaceSource {
  id: string;
  name: string;
  index_url: string;
  official: boolean;
  fingerprint: string;
}

export interface PluginMarketplacePreview extends PluginMarketplaceSource {
  public_key: string;
}

export interface PluginConfigItem {
  key: string;
  description?: Record<string, string>;
  default: unknown;
  schema?: Record<string, unknown> | null;
}

export interface PluginCredentialDeclaration {
  kind: "owned" | "provider";
  id: string;
  label?: string;
  description?: string | null;
  provider_id?: string;
}

export interface PluginModelContribution {
  id: string;
  name?: string | null;
  context_window: number;
  max_output_tokens: number;
  input_image?: boolean;
  input_pdf?: boolean;
  cap_structured?: boolean;
  cap_strict_tools?: boolean;
  cap_web_search?: boolean;
  reasoning_levels?: string[];
  default_reasoning_level?: string | null;
  reasoning_labels?: Record<string, string>;
  reasoning_params?: Record<string, unknown>;
  parallel_tool_calls?: boolean;
}

/** A model provider a package declares. The host runs it through one of its
 * own protocol adapters; the plugin supplies declarations, not request code. */
export interface PluginProviderContribution {
  id: string;
  name: string;
  icon?: string | null;
  base_url: string;
  api_format: ApiFormat;
  credential?: string | null;
  models: PluginModelContribution[];
}

/** One package's runtime-registered contributions, keyed by
 * `"<package>:<digest>"` in the snapshot. */
export interface PluginRuntimeContributions {
  [packageDigest: string]: {
    themes?: { id: string; entry: string }[];
    commands?: PluginCommand[];
    providers?: PluginProviderContribution[];
  };
}

export interface PluginContributionConflict {
  kind: string;
  name: string;
  winner: string;
  losers: string[];
}

export interface PluginPackageInfo {
  id: string;
  name: string;
  version: string;
  digest: string;
  root: string;
  source: "built_in" | "user" | { project: { workspace: string } };
  enabled: boolean;
  /** The manifest needs a newer host: files and the enable choice are kept,
   * the backend and contributions are not activated. */
  incompatible?: string | null;
  backend?: string | null;
  capabilities: PluginCapabilityRequest[];
  ui_extensions?: PluginUiExtensions;
  contributions: {
    themes?: { id: string; entry: string }[];
    tools?: unknown[];
    commands?: PluginCommand[];
    providers?: PluginProviderContribution[];
    credentials?: PluginCredentialDeclaration[];
    config?: { items?: PluginConfigItem[] };
    [key: string]: unknown;
  };
}

export interface PluginCommand {
  id: string;
  title: Record<string, string>;
  export?: string | null;
  order: number;
  enabled: boolean;
}

export type PluginScope = "user" | { project: { workspace: string } };

export interface PluginSkillInfo {
  name: string;
  dir_name: string;
  path: string;
  description: string;
  when_to_use?: string | null;
  scope: PluginScope;
  package?: string | null;
  enabled: boolean;
  overrides_user: boolean;
  has_frontmatter: boolean;
  markdown?: string | null;
  read_only?: boolean;
}

export interface PluginSkillsSnapshot {
  user_path: string;
  project_path?: string | null;
  project_trusted?: boolean | null;
  skills: PluginSkillInfo[];
}

export interface PluginWorkspace {
  path: string;
  name: string;
  current: boolean;
}

export interface PluginServiceSnapshot {
  generation: number;
  locale: string;
  scope: PluginScope;
  workspaces: PluginWorkspace[];
  skills: PluginSkillsSnapshot;
}

export type SkillAction =
  | { kind: "create" | "update"; data: { scope: PluginScope; dir_name: string; markdown: string } }
  | { kind: "delete"; data: { scope: PluginScope; dir_name: string } }
  | { kind: "set_enabled"; data: { scope: PluginScope; path: string; enabled: boolean } };

export function skillScopeKey(scope: PluginScope): string {
  return scope === "user" ? "user" : `project:${scope.project.workspace}`;
}

export function skillActionScope(action: SkillAction): PluginScope {
  return action.data.scope;
}

export type PluginMessageKind = "lifecycle.hello" | "lifecycle.start" | "lifecycle.ready" | "lifecycle.health" | "lifecycle.stop" | "lifecycle.failed" | "contribution.register" | "contribution.remove" | "service.request" | "service.response" | "service.event" | "tools.call" | "tools.select" | "tools.result" | "log.event" | "host.action" | "runtime";
export type PluginStream = "lifecycle" | "events" | "contributions" | "tools" | "services" | "logs";
export type PluginService = "storage_read" | "storage_write" | "config_read" | "config_write" | "http_request" | "credential_set" | "credential_clear" | "session_read" | "workspace_read" | "navigation_open" | "composer_submit" | "resource_read" | "locale_read" | "git_status" | "git_diff" | "git_log" | "git_show" | "git_branches" | "workspace_file_read";
export type PluginLifecycleState = "discovered" | "verified" | "installed" | "enabled" | "preparing" | "starting" | "retrying" | "active" | "stopping" | "stopped" | "failed";

export interface PluginProtocolError {
  code: string;
  message: string;
  retryable: boolean;
}

export interface PluginRuntimeMetrics {
  pendingRequests: number;
  timedOutRequests: number;
  cancelledRequests: number;
  queueDepth: number;
  droppedEvents: number;
  networkBytes: number;
  storageBytes: number;
}

export interface PluginRuntimeState {
  state: PluginLifecycleState;
  epoch: number;
  generation: number;
  attempt?: number;
  retryAfterMs?: number | null;
  message?: string | null;
  metrics?: PluginRuntimeMetrics;
}

export interface DeveloperConfig {
  show_fps?: boolean;
}

export type BrowserMode = "headless" | "headed" | "attach";

export interface BrowserConfig {
  mode?: BrowserMode;
  cdp_url?: string | null;
  executable?: string | null;
}

export interface DesktopConfig {
  enabled?: boolean;
  denied_apps?: string[];
  allowed_apps?: string[];
  max_screenshot_edge?: number;
}

export interface LspServerConfig {
  enabled?: boolean;
  command?: string | null;
  args?: string[];
  extensions?: string[];
  root_markers?: string[];
  solution?: string | null;
  configuration?: string | null;
  platform?: string | null;
  env?: Record<string, string>;
  initialization_options?: Record<string, unknown> | null;
}

export interface LspConfig {
  enabled?: boolean;
  idle_timeout_secs?: number;
  servers?: Record<string, LspServerConfig>;
}

export interface HistorySearchConfig {
  enabled?: boolean;
}

export interface LspServerStatus {
  id: string;
  label: string;
  extensions: string[];
  enabled: boolean;
  available: boolean;
  resolved_command?: string | null;
  candidates?: string[];
  adapter?: string | null;
  builtin: boolean;
}

export type SandboxEnforcement = "full" | "partial";

export interface SandboxCapabilities {
  write_confine: boolean;
  read_deny: boolean;
  network_block: boolean;
  domain_proxy: boolean;
}

export type SandboxNetworkMode = "allow" | "block" | "allowlist";
export type SandboxUnknownDomainPolicy = "deny" | "prompt";

export interface SandboxConfig {
  enabled?: boolean;
  allow_degraded?: boolean;
  network_mode?: SandboxNetworkMode | null;
  allowed_domains?: string[];
  unknown_domain_policy?: SandboxUnknownDomainPolicy;
  deny_read?: string[];
  [key: string]: unknown;
}

export interface PermissionFileSnapshot {
  allow: string[];
  deny: string[];
  path: string;
}

export interface PermissionsStateSnapshot {
  user: PermissionFileSnapshot;
  project: PermissionFileSnapshot | null;
  project_trusted: boolean;
}

export type SubagentSource = "built_in" | "plugin" | "user" | "project";

export interface SubagentProfileSnapshot {
  name: string;
  description: string;
  source: SubagentSource;
  plugin_id?: string | null;
  path?: string | null;
  tools?: string[] | null;
  subagents?: string[] | null;
  declared_model?: string | null;
  declared_thought_level?: string | null;
  override_model?: string | null;
  override_thought_level?: string | null;
  effective_model?: string | null;
  effective_thought_level?: string | null;
  max_turns?: number | null;
  inject_agents_md: boolean;
  system_prompt: string;
  editable: boolean;
  shadows_builtin: boolean;
}

export interface SubagentsSnapshot {
  cwd: string;
  user_dir: string;
  project_dir: string;
  project_trusted: boolean;
  untrusted_project_count: number;
  profiles: SubagentProfileSnapshot[];
  available_tools: string[];
}

export interface SubagentSaveInput {
  name: string;
  previous_name?: string | null;
  scope: "user" | "project";
  description: string;
  tools?: string[] | null;
  subagents?: string[] | null;
  model?: string | null;
  thought_level?: string | null;
  max_turns?: number | null;
  inject_agents_md: boolean;
  system_prompt: string;
}

export interface SecurityConfig {
  trusted_projects?: string[];
  guardian_provider_id?: string | null;
  guardian_model_id?: string | null;
}

export interface HookEntryConfig {
  matcher?: string | null;
  command?: string;
  timeout_ms?: number | null;
  background?: boolean;
  status_message?: string | null;
  enabled?: boolean;
  [key: string]: unknown;
}

export interface HooksConfig {
  enabled?: boolean;
  timeout_ms?: number;
  max_output_bytes?: number;
  session_start?: HookEntryConfig[];
  user_prompt_submit?: HookEntryConfig[];
  pre_tool_use?: HookEntryConfig[];
  permission_request?: HookEntryConfig[];
  post_tool_use?: HookEntryConfig[];
  post_tool_use_failure?: HookEntryConfig[];
  stop?: HookEntryConfig[];
  [key: string]: unknown;
}

export interface McpServerRecord {
  name: string;
  scope: "user" | "project";
  transport: "stdio" | "http" | string;
  command?: string | null;
  args: string[];
  url?: string | null;
  timeout_ms: number;
  disabled: boolean;
  has_env: boolean;
  env_keys: string[];
  has_headers: boolean;
  header_keys: string[];
  has_oauth: boolean;
  trusted: boolean;
  error?: string | null;
}

export interface McpServerUpsertInput {
  name: string;
  original_name?: string | null;
  transport: "stdio" | "http";
  command?: string | null;
  args?: string[];
  env?: Record<string, string> | null;
  url?: string | null;
  headers?: Record<string, string> | null;
  timeout_ms?: number | null;
  disabled?: boolean;
}

export interface WorkspaceAgentsMdEntry {
  label: string;
  path: string;
}

export interface WorkspaceMemoryInfo {
  path: string;
  exists: boolean;
  lines: number;
  max_lines: number;
  preview: string;
}

export interface WorkspaceHooksSummary {
  enabled: boolean;
  total: number;
  counts: {
    session_start: number;
    user_prompt_submit: number;
    pre_tool_use: number;
    permission_request: number;
    post_tool_use: number;
    post_tool_use_failure: number;
    stop: number;
  };
}

export interface WorkspaceContextInfo {
  cwd: string;
  trusted: boolean;
  agents_md: WorkspaceAgentsMdEntry[];
  memory: WorkspaceMemoryInfo;
  mcp_servers: McpServerRecord[];
  hooks: WorkspaceHooksSummary;
}

export interface PlatformSandboxStatus {
  enabled: boolean;
  supported: boolean;
  backend: string;
  detail?: string | null;
  enforcement?: SandboxEnforcement | null;
  capabilities?: SandboxCapabilities;
  allow_degraded?: boolean;
  full_supported?: boolean;
  degraded_available?: boolean;
  degraded_backend?: string | null;
  degraded_detail?: string | null;
}

export interface ProcessSample {
  cpu?: number | null;
  memory?: number | null;
  gpu?: number | null;
}

export interface AgentsConfig {
  max_delegation_depth?: number;
}

export type HeroEffectId = "chrome" | "aurora" | "glass" | "matrix" | "nebula";

export type CodeMode = "off" | "hybrid" | "code_only";

export interface AppConfig {
  agents?: AgentsConfig;
  default_provider?: string | null;
  default_model?: string | null;
  default_delivery?: MessageDelivery;
  providers: ProviderConfig[];
  language?: "system" | "zh-CN" | "en" | null;
  theme?: string | null;
  theme_mode?: "system" | "light" | "dark" | null;
  hero_effect?: HeroEffectId | null;
  sandbox?: SandboxConfig;
  security?: SecurityConfig;
  hooks?: HooksConfig;
  browser?: BrowserConfig;
  desktop?: DesktopConfig;
  lsp?: LspConfig;
  history_search?: HistorySearchConfig;
  code_mode?: CodeMode;
  developer?: DeveloperConfig;
  [key: string]: unknown;
}

export type AssignmentStatus =
  | "queued"
  | "running"
  | "waiting"
  | "needs_input"
  | "completed"
  | "failed"
  | "cancelled";

export type AssignmentKind =
  | "control_plane_dispatch"
  | "bot_delegation"
  | "channel_member_turn";

export interface Assignment {
  assignment_id: string;
  kind: AssignmentKind;
  parent_assignment_id?: string | null;
  channel_id?: string | null;
  device_id?: string | null;
  target_session_id?: string | null;
  source_bot_id?: string | null;
  target_bot_id?: string | null;
  prompt: string;
  status: AssignmentStatus;
  depth: number;
  hop: number;
  has_external_side_effect: boolean;
  stall_count: number;
  consecutive_error_count: number;
  last_error_signature?: string | null;
  summary: string;
  error?: string | null;
  created_at_ms: number;
  updated_at_ms: number;
  ended_at_ms?: number | null;
}

export interface AssignmentEvent {
  event_id: string;
  assignment_id: string;
  from_status?: AssignmentStatus | null;
  to_status: AssignmentStatus;
  detail: string;
  created_at_ms: number;
}

export interface TeamWorkspaceBinding {
  device_id?: string | null;
  cwd: string;
}

export interface TeamChannel {
  channel_id: string;
  name: string;
  description: string;
  member_bot_ids: string[];
  lead_bot_id?: string | null;
  workspaces: TeamWorkspaceBinding[];
  shared_memory_scope: string;
  max_mention_hops: number;
  max_turns_per_trigger: number;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface TeamThread {
  thread_id: string;
  channel_id: string;
  title: string;
  created_at_ms: number;
  updated_at_ms: number;
}

export type TeamSenderKind = "human" | "bot" | "system";

export type TeamStepKind = "reasoning" | "tool";
export type TeamStepStatus = "running" | "done" | "error";

export interface TeamActivityStep {
  id: string;
  kind: TeamStepKind;
  tool?: string;
  summary?: string;
  detail?: string;
  output?: string;
  status: TeamStepStatus;
  duration_ms?: number | null;
  approval_pending?: boolean;
}

export type TeamTaskCardEvent = "created" | "in_review" | "blocked" | "done";

export interface TeamTaskCardMeta {
  task_id: string;
  number: number;
  title: string;
  status: TaskStatus;
  event: TeamTaskCardEvent;
  assignee_bot_id?: string | null;
  summary?: string | null;
}

export interface TeamMessage {
  message_id: string;
  channel_id: string;
  thread_id?: string | null;
  sender_kind: TeamSenderKind;
  sender_id: string;
  sender_name: string;
  content: string;
  mentions: string[];
  reply_to_message_id?: string | null;
  images?: PendingImage[];
  assignment_id?: string | null;
  hop: number;
  steps?: TeamActivityStep[];
  duration_ms?: number | null;
  task_card?: TeamTaskCardMeta | null;
  created_at_ms: number;
}

export type TaskStatus = "todo" | "in_progress" | "in_review" | "blocked" | "done" | "cancelled";

export type TaskExecutionMode = "local" | "worktree";

export type TeamTaskAttachmentKind = "image" | "video" | "file";

export interface TaskAttachment {
  attachment_id: string;
  name: string;
  mime: string;
  kind: TeamTaskAttachmentKind;
  path: string;
  size_bytes: number;
  created_at_ms: number;
}

export interface TaskComment {
  comment_id: string;
  task_id: string;
  channel_id: string;
  author_kind: TeamSenderKind;
  author_id: string;
  author_name: string;
  content: string;
  attachments?: TaskAttachment[];
  created_at_ms: number;
}

export interface Task {
  task_id: string;
  channel_id: string;
  number?: number;
  title: string;
  description: string;
  assignee_bot_id?: string | null;
  status: TaskStatus;
  result_summary?: string | null;
  assignment_id?: string | null;
  depends_on?: string[];
  parent_task_id?: string | null;
  thread_id?: string | null;
  execution_mode?: TaskExecutionMode;
  base_branch?: string | null;
  worktree_id?: string | null;
  workspace_cwd?: string | null;
  active_session_id?: string | null;
  attachments?: TaskAttachment[];
  creator_name?: string | null;
  comment_count?: number;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface TaskWorktreePrepareResult {
  task: Task;
  status: WorktreeStatus;
  cwd: string;
  derived_base?: string | null;
  reused: boolean;
}

export interface TaskDispatchResult {
  dispatched: boolean;
  conflict?: boolean;
  active_session_id?: string | null;
  active_label?: string | null;
  task?: Task;
  session_id?: string | null;
  reused_session?: boolean;
  steered?: boolean;
  cwd?: string | null;
  branch?: string | null;
  worktree_status?: WorktreeStatus | null;
  error?: string;
}

export type TaskReviewAcceptAction = "merge_and_cleanup" | "keep_branch" | "done_only";

export interface TaskReviewAcceptResult {
  task: Task;
  merge_result?: WorktreeMergeResult | null;
  worktree_removed: boolean;
  branch_retained: boolean;
  kept_dirty_worktree: boolean;
}

export interface TeamSendOutcome {
  human_message: TeamMessage;
  bot_messages: TeamMessage[];
  assignments: Assignment[];
  halted_reason?: string | null;
  queued?: boolean;
}

export interface TeamStreamUpdate {
  channel_id: string;
  thread_id?: string | null;
  bot_id: string;
  bot_name: string;
  session_id?: string | null;
  running: boolean;
  text: string;
  tool_status?: string | null;
  steps?: TeamActivityStep[];
  started_at_ms?: number | null;
  queued_bots?: string[];
  hop?: number;
}

export interface TeamMessageSearchHit {
  message_id: string;
  channel_id: string;
  thread_id?: string | null;
  sender_kind: TeamSenderKind;
  sender_id: string;
  sender_name: string;
  before: string;
  hit: string;
  after: string;
  created_at_ms: number;
}

export type SideQuestionDeltaKind = "reasoning" | "text";

export interface SideQuestionToolItem {
  callId: string;
  tool: string;
  summary: string;
  done: boolean;
  isError: boolean;
}

export interface SideQuestionTurn {
  turnId: string;
  question: string;
  quotedText?: string | null;
  reasoning: string;
  text: string;
  tools: SideQuestionToolItem[];
  streaming: boolean;
  aborted?: boolean;
  error?: string | null;
}

export interface SideQuestionSessionState {
  sideId: string;
  open: boolean;
  draftQuote: string | null;
  turns: SideQuestionTurn[];
  running: boolean;
}

export function eventKind(event: Payload): string {
  return Object.keys(event)[0] ?? "";
}

export function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  const value = error as Payload;
  if (value?.kind === "contextual") return errorMessage(value.error);
  if (value && typeof value.detail === "string") return value.detail;
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}
