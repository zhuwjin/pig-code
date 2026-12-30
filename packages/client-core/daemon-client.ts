import websocket, { type WebSocketConnection } from "websocket";
import {
  WS_COMPRESSION_GZIP,
  WS_COMPRESSION_HEADER,
  decodeWireFrame,
  encodeWireFrame,
} from "./wire";
import type {
  BotParticipation,
  DispatchSessionState,
  ExpertStreamUpdate,
  McpServerRecord,
  McpServerUpsertInput,
  TeamActivityStep,
  TeamStreamUpdate,
  WorkspaceContextInfo,
} from "./protocol";

export interface LocalDaemonHost {
  readEndpoint(): Promise<DaemonEndpoint | null>;
  connectLocal(options: {
    selftest: boolean;
    selftestUntrusted: boolean;
    openEndpoint: (endpoint: DaemonEndpoint) => Promise<WebSocketConnection>;
  }): Promise<WebSocketConnection>;
  dispose(): void;
}

let defaultLocalDaemonHostFactory: (() => LocalDaemonHost) | null = null;

export function setDefaultLocalDaemonHost(factory: (() => LocalDaemonHost) | null): void {
  defaultLocalDaemonHostFactory = factory;
}

export type DaemonConnectionState =
  | "idle"
  | "connecting"
  | "connected"
  | "reconnecting"
  | "disconnected";

export interface LanConnectionStatus {
  enabled: boolean;
  address?: string | null;
  ws_url?: string | null;
  token?: string | null;
  pairing_uri?: string | null;
  device_name?: string | null;
}

export interface DaemonAgentOptions {
  localHost?: LocalDaemonHost;
  initialTarget?: DaemonTarget;
}

export interface DaemonEndpoint {
  protocol: number;
  address: string;
  token: string;
  pid: number;
}

export interface EventCursor {
  epoch: string;
  sequence: number;
}

export interface DaemonInfo {
  cwd: string;
  data_dir: string;
  protocol: number;
  pid: number;
  selftest: boolean;
}

export interface DirectoryEntry {
  name: string;
  path: string;
  is_dir: boolean;
}

export interface DirectoryListing {
  path: string;
  parent: string | null;
  entries: DirectoryEntry[];
  roots: string[];
}

export interface TerminalInfo {
  terminal_id: string;
  shell: string;
  exited?: boolean;
}

export interface RelayConnectionStatus {
  configured: boolean;
  connected: boolean;
  relay_url?: string | null;
  user_id?: string | null;
  username?: string | null;
  display_name?: string | null;
  avatar_url?: string | null;
  device_id?: string | null;
  device_name?: string | null;
  session_token?: string | null;
  last_error?: string | null;
}

export interface RelayAuthProviders {
  allow_registration: boolean;
  allow_password_registration?: boolean;
  allow_oauth_registration?: boolean;
  oauth: {
    google: boolean;
    github: boolean;
  };
}

export interface RelayDeviceInfo {
  device_id: string;
  name: string;
  os: string;
  arch: string;
  online: boolean;
  last_seen_ms: number;
  workspaces: string[];
  daemon_protocol: number;
}

export interface DeviceCodeStartResponse {
  device_code: string;
  user_code: string;
  verification_uri: string;
  expires_in_secs: number;
  interval_secs: number;
}

export interface DeviceCodePollResult {
  status: "pending" | "expired" | "approved";
  relay?: RelayConnectionStatus;
}

export type RemoteDeviceKind = "ssh" | "wsl" | "docker";
export type SshAuthMethod = "password" | "private_key";
export type ProvisionMode = "local_upload" | "remote_download";
export type RemoteDeviceStatus =
  | "idle"
  | "connecting"
  | "downloading"
  | "uploading"
  | "verifying"
  | "connected"
  | "error";

export interface RemoteDeviceRecord {
  id: string;
  name: string;
  kind: RemoteDeviceKind;
  host?: string | null;
  port?: number | null;
  username?: string | null;
  auth_method: SshAuthMethod;
  identity_file?: string | null;
  has_password: boolean;
  distro?: string | null;
  container?: string | null;
  default_path?: string | null;
  provision_mode: ProvisionMode;
  release_tag: string;
  release_base_url?: string | null;
  status: RemoteDeviceStatus;
  status_detail?: string | null;
  last_error?: string | null;
  remote_os?: string | null;
  remote_arch?: string | null;
  server_version?: string | null;
  binary_path?: string | null;
  sandbox_backend?: string | null;
  supports_sandbox: boolean;
  created_at_ms: number;
  last_connected_ms?: number | null;
}

export interface RemoteDeviceInput {
  id?: string;
  name?: string;
  kind: RemoteDeviceKind;
  host?: string;
  port?: number;
  username?: string;
  auth_method?: SshAuthMethod;
  password?: string;
  identity_file?: string;
  distro?: string;
  container?: string;
  default_path?: string;
  provision_mode?: ProvisionMode;
  release_tag?: string;
  release_base_url?: string;
  auto_connect?: boolean;
}

export interface SshConfigHostEntry {
  alias: string;
  hostname?: string | null;
  port?: number | null;
  user?: string | null;
  identity_file?: string | null;
}

export interface DockerContainerEntry {
  name: string;
  image: string;
  status: string;
}

export interface RemoteDiscoveryResult {
  ssh_hosts: SshConfigHostEntry[];
  wsl_distros: string[];
  docker_containers: DockerContainerEntry[];
}

export type DaemonTarget =
  | { kind: "local" }
  | {
      kind: "remote";
      relayUrl: string;
      sessionToken: string;
      deviceId: string;
      deviceName: string;
    }
  | {
      kind: "lan";
      url: string;
      token: string;
      deviceName: string;
    };

function relayWsUrl(relayUrl: string, path: string): string {
  const trimmed = relayUrl.trim().replace(/\/+$/, "");
  if (trimmed.startsWith("https://")) return `wss://${trimmed.slice("https://".length)}${path}`;
  if (trimmed.startsWith("http://")) return `ws://${trimmed.slice("http://".length)}${path}`;
  if (trimmed.startsWith("ws://") || trimmed.startsWith("wss://")) return `${trimmed}${path}`;
  return `ws://${trimmed}${path}`;
}

type EventListener = (rawEventsJson: string) => void;
type PluginListener = (rawPayload: string) => void;
type RoutineRunFinishedListener = (routine: unknown, run: unknown) => void;
type RoutinesUpdatedListener = () => void;
type TeamUpdatedListener = (channelId: string | null) => void;
type TeamStreamListener = (update: TeamStreamUpdate) => void;
type ExpertStreamListener = (update: ExpertStreamUpdate) => void;
type DispatchStateListener = (state: DispatchSessionState) => void;
type TerminalOutputListener = (terminalId: string, data: string) => void;
type TerminalExitListener = (terminalId: string) => void;
type CwdListener = (cwd: string) => void;

interface PendingRpc {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
}

export const DAEMON_PROTOCOL_VERSION = 1;
const RECONNECT_BACKOFF_MS = [150, 300, 600, 1000, 1500];

let activeClient: DaemonAgent | null = null;

export function getActiveDaemonClient(): DaemonAgent | null {
  return activeClient;
}

export function parseEndpointLine(text: string): DaemonEndpoint | null {
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line.startsWith("{")) continue;
    try {
      const parsed = JSON.parse(line) as Partial<DaemonEndpoint>;
      if (
        typeof parsed.address === "string" &&
        typeof parsed.token === "string" &&
        typeof parsed.protocol === "number"
      ) {
        return {
          protocol: parsed.protocol,
          address: parsed.address,
          token: parsed.token,
          pid: typeof parsed.pid === "number" ? parsed.pid : 0,
        };
      }
    } catch {
      // Ignore non-JSON lines on stdout.
    }
  }
  return null;
}

function snapshotToEvents(snapshot: Record<string, any>): Record<string, any>[] {
  const sessionId = snapshot.session_id;
  const events: Record<string, any>[] = [];
  if (snapshot.configuration) {
    const c = snapshot.configuration;
    events.push({
      SessionConfigured: {
        session_id: sessionId,
        cwd: c.cwd,
        model: c.model,
        provider_name: c.provider_name,
        provider_id: c.provider_id ?? null,
        model_id: c.model_id ?? null,
        reasoning_level: c.reasoning_level ?? null,
        permissions: c.permissions,
        plan_enabled: c.plan_enabled ?? false,
        bot_id: c.bot_id ?? null,
        global: Boolean(c.global),
        remote_device_id: c.remote_device_id ?? null,
        channel_id: c.channel_id ?? null,
      },
    });
  }
  events.push({
    ConversationSnapshot: {
      session_id: sessionId,
      agent_id: null,
      title: null,
      subtitle: null,
      items: snapshot.items ?? [],
      turns: snapshot.turns ?? [],
      running: Boolean(snapshot.running),
      run_id: null,
    },
  });
  events.push({
    QueueChanged: {
      session_id: sessionId,
      items: snapshot.pending_queue ?? [],
    },
  });
  events.push({
    SteerChanged: {
      session_id: sessionId,
      items: snapshot.steer_queue ?? [],
    },
  });
  events.push({
    TodoListChanged: {
      session_id: sessionId,
      items: snapshot.todos ?? [],
    },
  });
  events.push({
    JobListChanged: {
      session_id: sessionId,
      tasks: snapshot.tasks ?? [],
    },
  });
  events.push({
    SessionNotificationQueueChanged: {
      session_id: sessionId,
      notifications: snapshot.session_notifications ?? [],
    },
  });
  if (snapshot.context_usage) {
    const u = snapshot.context_usage;
    events.push({
      ContextUsage: {
        session_id: sessionId,
        used: u.used,
        total: u.total,
        cache_read_total: u.cache_read_total ?? 0,
        input_total: u.input_total ?? 0,
        output_total: u.output_total ?? 0,
        steps_total: u.steps_total ?? 0,
        decode_ms_total: u.decode_ms_total ?? 0,
        recent_output: u.recent_output ?? 0,
        recent_decode_ms: u.recent_decode_ms ?? 0,
        recent_ttft_ms: u.recent_ttft_ms ?? 0,
      },
    });
  }
  if (snapshot.context_breakdown) {
    events.push({
      ContextBreakdownChanged: {
        session_id: sessionId,
        breakdown: snapshot.context_breakdown,
      },
    });
  }
  for (const approval of snapshot.pending_approvals ?? []) {
    events.push({
      ApprovalRequested: {
        session_id: sessionId,
        request_id: approval.request_id,
        tool: approval.tool,
        detail: approval.detail,
        danger_key: approval.danger_key ?? null,
        requested_write_roots: approval.requested_write_roots ?? [],
        available_decisions: approval.available_decisions ?? [],
        dispatch_provenance: approval.dispatch_provenance ?? null,
      },
    });
  }
  for (const question of snapshot.pending_questions ?? []) {
    events.push({
      QuestionRequested: {
        session_id: sessionId,
        request_id: question.request_id,
        questions: question.questions,
        dispatch_provenance: question.dispatch_provenance ?? null,
        awaiting_dispatcher: Boolean(question.awaiting_dispatcher),
        escalated_reason: question.escalated_reason ?? null,
      },
    });
  }
  return events;
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

type ConnectionStateListener = (state: DaemonConnectionState, error?: string | null) => void;

export class DaemonAgent {
  private readonly selftest: boolean;
  private readonly selftestUntrusted: boolean;
  private readonly localHost: LocalDaemonHost | null;
  private cwdValue = ".";
  private target: DaemonTarget = { kind: "local" };
  private targetGeneration = 0;

  getTarget(): DaemonTarget {
    return this.target;
  }
  private localEndpoint: DaemonEndpoint | null = null;
  private socket: WebSocketConnection | null = null;
  private outboundGzip = false;
  private cursor: EventCursor | null = null;
  private activeSessionId: string | null = null;
  private connectPromise: Promise<void> | null = null;
  private connectionStatus: DaemonConnectionState = "idle";
  private lastConnectionError: string | null = null;
  private disposed = false;
  private rpcSeq = 0;
  private writeChain: Promise<void> = Promise.resolve();
  private readonly queuedFrames: string[] = [];
  private readonly pendingRpcs = new Map<string, PendingRpc>();
  private readonly eventListeners = new Set<EventListener>();
  private readonly pluginListeners = new Set<PluginListener>();
  private readonly routineRunFinishedListeners = new Set<RoutineRunFinishedListener>();
  private readonly routinesUpdatedListeners = new Set<RoutinesUpdatedListener>();
  private readonly teamUpdatedListeners = new Set<TeamUpdatedListener>();
  private readonly teamStreamListeners = new Set<TeamStreamListener>();
  private readonly expertStreamListeners = new Set<ExpertStreamListener>();
  private readonly dispatchStateListeners = new Set<DispatchStateListener>();
  private readonly terminalOutputListeners = new Set<TerminalOutputListener>();
  private readonly terminalExitListeners = new Set<TerminalExitListener>();
  private readonly cwdListeners = new Set<CwdListener>();
  private readonly connectionListeners = new Set<ConnectionStateListener>();
  private readonly bufferedEventBatches: string[] = [];
  private readonly bufferedPluginEvents: string[] = [];

  constructor(
    _cwd: string | null = null,
    selftest = false,
    selftestUntrusted = false,
    options?: DaemonAgentOptions,
  ) {
    this.selftest = selftest;
    this.selftestUntrusted = selftestUntrusted;
    this.localHost = options?.localHost ?? (defaultLocalDaemonHostFactory ? defaultLocalDaemonHostFactory() : null);
    if (options?.initialTarget) {
      this.target = options.initialTarget;
    }
    activeClient = this;
  }

  get connectionState(): DaemonConnectionState {
    return this.connectionStatus;
  }

  onConnectionChange(listener: ConnectionStateListener): () => void {
    this.connectionListeners.add(listener);
    listener(this.connectionStatus, this.lastConnectionError);
    return () => this.connectionListeners.delete(listener);
  }

  private setConnectionState(next: DaemonConnectionState, error: string | null = null): void {
    this.connectionStatus = next;
    this.lastConnectionError = error;
    for (const listener of this.connectionListeners) {
      listener(next, error);
    }
  }

  async reconnectNow(): Promise<void> {
    if (this.disposed) return;
    if (this.socket) return;
    this.connectPromise = null;
    await this.ensureConnected();
  }

  async disconnect(): Promise<void> {
    this.targetGeneration += 1;
    const oldSocket = this.socket;
    this.socket = null;
    this.outboundGzip = false;
    this.connectPromise = null;
    this.cursor = null;
    this.activeSessionId = null;
    this.queuedFrames.length = 0;
    for (const [, pending] of this.pendingRpcs) {
      pending.reject(new Error("disconnected"));
    }
    this.pendingRpcs.clear();
    this.setConnectionState("disconnected", null);
    if (oldSocket) {
      try {
        await oldSocket.close();
      } catch {
        // Ignore close errors.
      }
    }
  }

  get cwd(): string {
    return this.cwdValue;
  }

  get currentTarget(): DaemonTarget {
    return this.target;
  }

  get daemonHttpOrigin(): string | null {
    if (!this.localEndpoint?.address) return null;
    return `http://${this.localEndpoint.address}`;
  }

  async switchTarget(next: DaemonTarget): Promise<void> {
    this.targetGeneration += 1;
    this.target = next;
    const oldSocket = this.socket;
    this.socket = null;
    this.outboundGzip = false;
    this.connectPromise = null;
    this.cursor = null;
    this.activeSessionId = null;
    this.cwdValue = ".";
    this.queuedFrames.length = 0;
    for (const [, pending] of this.pendingRpcs) {
      pending.reject(new Error("switched target device"));
    }
    this.pendingRpcs.clear();
    if (oldSocket) {
      try {
        await oldSocket.close();
      } catch {
        // Ignore close errors while switching targets.
      }
    }
    await this.ensureConnected();
  }

  onCwdChange(listener: CwdListener): () => void {
    this.cwdListeners.add(listener);
    if (this.cwdValue && this.cwdValue !== ".") listener(this.cwdValue);
    return () => this.cwdListeners.delete(listener);
  }

  onTerminalOutput(listener: TerminalOutputListener): () => void {
    this.terminalOutputListeners.add(listener);
    return () => this.terminalOutputListeners.delete(listener);
  }

  onTerminalExit(listener: TerminalExitListener): () => void {
    this.terminalExitListeners.add(listener);
    return () => this.terminalExitListeners.delete(listener);
  }

  onRoutineRunFinished(listener: RoutineRunFinishedListener): () => void {
    this.routineRunFinishedListeners.add(listener);
    return () => this.routineRunFinishedListeners.delete(listener);
  }

  onRoutinesUpdated(listener: RoutinesUpdatedListener): () => void {
    this.routinesUpdatedListeners.add(listener);
    return () => this.routinesUpdatedListeners.delete(listener);
  }

  onTeamUpdated(listener: TeamUpdatedListener): () => void {
    this.teamUpdatedListeners.add(listener);
    return () => this.teamUpdatedListeners.delete(listener);
  }

  onTeamStream(listener: TeamStreamListener): () => void {
    this.teamStreamListeners.add(listener);
    return () => this.teamStreamListeners.delete(listener);
  }

  onExpertStream(listener: ExpertStreamListener): () => void {
    this.expertStreamListeners.add(listener);
    return () => this.expertStreamListeners.delete(listener);
  }

  onDispatchState(listener: DispatchStateListener): () => void {
    this.dispatchStateListeners.add(listener);
    return () => this.dispatchStateListeners.delete(listener);
  }

  async listen(listener: EventListener): Promise<void> {
    this.eventListeners.add(listener);
    if (this.bufferedEventBatches.length > 0) {
      const pending = this.bufferedEventBatches.splice(0);
      for (const batch of pending) listener(batch);
    }
    await this.ensureConnected();
  }

  async listenPlugins(listener: PluginListener): Promise<void> {
    this.pluginListeners.add(listener);
    if (this.bufferedPluginEvents.length > 0) {
      const pending = this.bufferedPluginEvents.splice(0);
      for (const payload of pending) listener(payload);
    }
    await this.ensureConnected();
  }

  private ensureConnected(): Promise<void> {
    if (this.socket) return Promise.resolve();
    if (!this.connectPromise) {
      this.connectPromise = this.connectInternal().catch((error) => {
        this.connectPromise = null;
        this.emitBridgeError(error instanceof Error ? error.message : String(error));
        throw error;
      });
    }
    return this.connectPromise;
  }

  private async readEndpointFile(): Promise<DaemonEndpoint | null> {
    if (!this.localHost) return null;
    return this.localHost.readEndpoint();
  }

  private async connectDirectOrSpawn(): Promise<WebSocketConnection> {
    if (!this.localHost) {
      throw new Error("local pig-daemon host is unavailable on this platform");
    }
    return this.localHost.connectLocal({
      selftest: this.selftest,
      selftestUntrusted: this.selftestUntrusted,
      openEndpoint: (endpoint) => this.openSocket(endpoint),
    });
  }

  private async openSocket(endpoint: DaemonEndpoint): Promise<WebSocketConnection> {
    if (endpoint.protocol !== DAEMON_PROTOCOL_VERSION) {
      throw new Error(
        `unsupported daemon protocol ${endpoint.protocol} (expected ${DAEMON_PROTOCOL_VERSION})`,
      );
    }
    this.localEndpoint = endpoint;
    const conn = await websocket.connect(`ws://${endpoint.address}/`, {
      headers: {
        Authorization: `Bearer ${endpoint.token}`,
        [WS_COMPRESSION_HEADER]: WS_COMPRESSION_GZIP,
      },
    });
    const subscribeFrame = JSON.stringify({
      kind: "subscribe",
      after: this.cursor,
    });
    await conn.write(subscribeFrame);
    return conn;
  }

  private async openRemoteSocket(target: Extract<DaemonTarget, { kind: "remote" }>): Promise<WebSocketConnection> {
    const url = relayWsUrl(target.relayUrl, `/ws/client/${encodeURIComponent(target.deviceId)}`);
    const conn = await websocket.connect(url, {
      headers: {
        Authorization: `Bearer ${target.sessionToken}`,
        [WS_COMPRESSION_HEADER]: WS_COMPRESSION_GZIP,
      },
    });
    const subscribeFrame = JSON.stringify({
      kind: "subscribe",
      after: this.cursor,
    });
    await conn.write(subscribeFrame);
    return conn;
  }

  private async openLanSocket(target: Extract<DaemonTarget, { kind: "lan" }>): Promise<WebSocketConnection> {
    const normalized = target.url.trim().replace(/^http:\/\//i, "ws://").replace(/^https:\/\//i, "wss://");
    const url = normalized.startsWith("ws://") || normalized.startsWith("wss://")
      ? normalized
      : `ws://${normalized}`;
    const conn = await websocket.connect(url, {
      headers: {
        Authorization: `Bearer ${target.token}`,
        [WS_COMPRESSION_HEADER]: WS_COMPRESSION_GZIP,
      },
    });
    const subscribeFrame = JSON.stringify({
      kind: "subscribe",
      after: this.cursor,
    });
    await conn.write(subscribeFrame);
    return conn;
  }

  private async openActiveTargetSocket(): Promise<WebSocketConnection> {
    if (this.target.kind === "remote") {
      return this.openRemoteSocket(this.target);
    }
    if (this.target.kind === "lan") {
      return this.openLanSocket(this.target);
    }
    return this.connectDirectOrSpawn();
  }

  private async connectInternal(): Promise<void> {
    const generation = this.targetGeneration;
    this.setConnectionState("connecting", null);
    let conn: WebSocketConnection;
    try {
      conn = await this.openActiveTargetSocket();
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      if (generation === this.targetGeneration) {
        this.setConnectionState("disconnected", detail);
      }
      throw error;
    }
    if (this.disposed || generation !== this.targetGeneration) {
      try {
        await conn.close();
      } catch {
        // Ignore stale socket close errors.
      }
      return;
    }
    this.socket = conn;
    this.setConnectionState("connected", null);
    this.startReadLoop(conn);
    await this.sendBootstrap(false);
    await this.flushQueuedFrames();
  }

  private async sendBootstrap(resync: boolean): Promise<void> {
    const ops: Record<string, unknown>[] = [
      { ListSessions: null },
      { ListWorkspaces: null },
      { ListBots: null },
      { GetConfig: null },
    ];
    if (resync && this.activeSessionId) {
      ops.push({ OpenSession: { session_id: this.activeSessionId } });
    }
    for (const op of ops) {
      this.enqueueFrame(JSON.stringify({ kind: "op", op }));
    }
    void this.rpc<DaemonInfo>("daemon.info")
      .then((info) => {
        if (info && typeof info.cwd === "string" && info.cwd) {
          this.cwdValue = info.cwd;
          for (const listener of this.cwdListeners) listener(info.cwd);
        }
      })
      .catch(() => {
        // Ignore if daemon disconnected before info replied.
      });
  }

  private enqueueFrame(frame: string): void {
    const socket = this.socket;
    if (!socket) {
      this.queuedFrames.push(frame);
      void this.ensureConnected().catch(() => {});
      return;
    }
    const payload = encodeWireFrame(frame, this.outboundGzip);
    this.writeChain = this.writeChain
      .then(() => socket.write(payload))
      .catch(() => {
        // Disconnect will be observed and handled by the read loop.
      });
  }

  private async flushQueuedFrames(): Promise<void> {
    const socket = this.socket;
    if (!socket || this.queuedFrames.length === 0) return;
    const frames = this.queuedFrames.splice(0);
    for (const frame of frames) {
      const payload = encodeWireFrame(frame, this.outboundGzip);
      this.writeChain = this.writeChain.then(() => socket.write(payload)).catch(() => {});
    }
    await this.writeChain;
  }

  private startReadLoop(conn: WebSocketConnection): void {
    void (async () => {
      try {
        while (!this.disposed) {
          const frame = await conn.read();
          if (frame === null) break;
          this.handleMessage(decodeWireFrame(frame));
        }
      } catch (error) {
        if (!this.disposed) {
          this.handleDisconnect(conn, error instanceof Error ? error.message : String(error));
          return;
        }
      }
      if (!this.disposed) {
        this.handleDisconnect(conn, "daemon connection closed");
      }
    })();
  }

  private handleMessage(raw: string): void {
    let message: Record<string, any>;
    try {
      message = JSON.parse(raw) as Record<string, any>;
    } catch {
      return;
    }
    switch (message.kind) {
      case "subscription": {
        this.outboundGzip = message.compression === WS_COMPRESSION_GZIP;
        if (message.cursor) this.cursor = message.cursor as EventCursor;
        if (message.resync_required) {
          void this.sendBootstrap(true);
        }
        break;
      }
      case "batch": {
        if (typeof message.epoch === "string" && typeof message.sequence === "number") {
          this.cursor = { epoch: message.epoch, sequence: message.sequence };
        }
        const events = Array.isArray(message.events) ? message.events : [];
        if (events.length > 0) this.deliverEvents(JSON.stringify(events));
        break;
      }
      case "snapshot": {
        if (message.cursor) this.cursor = message.cursor as EventCursor;
        if (message.dispatch_state && typeof message.dispatch_state.session_id === "string") {
          for (const listener of this.dispatchStateListeners) {
            listener(message.dispatch_state as DispatchSessionState);
          }
        }
        const events = snapshotToEvents(message);
        if (events.length > 0) this.deliverEvents(JSON.stringify(events));
        break;
      }
      case "rpc_result": {
        const pending = this.pendingRpcs.get(message.id);
        if (pending) {
          this.pendingRpcs.delete(message.id);
          if (typeof message.error === "string" && message.error.length > 0) {
            pending.reject(new Error(message.error));
          } else {
            pending.resolve(message.result);
          }
        }
        break;
      }
      case "plugin_event": {
        if (typeof message.payload === "string") {
          this.deliverPluginEvent(message.payload);
        }
        break;
      }
      case "routine_run_finished": {
        if (message.routine && message.run) {
          for (const listener of this.routineRunFinishedListeners) {
            listener(message.routine, message.run);
          }
        }
        break;
      }
      case "routines_updated": {
        for (const listener of this.routinesUpdatedListeners) {
          listener();
        }
        break;
      }
      case "team_updated": {
        const channelId = typeof message.channel_id === "string" ? message.channel_id : null;
        for (const listener of this.teamUpdatedListeners) {
          listener(channelId);
        }
        break;
      }
      case "team_stream": {
        if (typeof message.channel_id === "string" && typeof message.bot_id === "string") {
          const rawSteps = Array.isArray(message.steps) ? (message.steps as TeamActivityStep[]) : [];
          const rawQueued = Array.isArray(message.queued_bots)
            ? message.queued_bots.filter((id): id is string => typeof id === "string" && id.length > 0)
            : [];
          const update: TeamStreamUpdate = {
            channel_id: message.channel_id,
            thread_id: typeof message.thread_id === "string" && message.thread_id.length > 0 ? message.thread_id : null,
            bot_id: message.bot_id,
            bot_name: typeof message.bot_name === "string" ? message.bot_name : message.bot_id,
            session_id: typeof message.session_id === "string" ? message.session_id : null,
            running: Boolean(message.running),
            text: typeof message.text === "string" ? message.text : "",
            tool_status: typeof message.tool_status === "string" ? message.tool_status : null,
            steps: rawSteps,
            started_at_ms: typeof message.started_at_ms === "number" ? message.started_at_ms : null,
            queued_bots: rawQueued,
            hop: typeof message.hop === "number" ? message.hop : 0,
          };
          for (const listener of this.teamStreamListeners) {
            listener(update);
          }
        }
        break;
      }
      case "expert_stream": {
        if (typeof message.session_id === "string" && typeof message.bot_id === "string") {
          const update: ExpertStreamUpdate = {
            session_id: message.session_id,
            bot_id: message.bot_id,
            bot_name: typeof message.bot_name === "string" ? message.bot_name : message.bot_id,
            model: typeof message.model === "string" ? message.model : null,
            running: Boolean(message.running),
            text: typeof message.text === "string" ? message.text : "",
          };
          for (const listener of this.expertStreamListeners) {
            listener(update);
          }
        }
        break;
      }
      case "dispatch_state": {
        if (typeof message.session_id === "string") {
          const state: DispatchSessionState = {
            session_id: message.session_id,
            provenance: message.provenance ?? null,
            human_taken_over: Boolean(message.human_taken_over),
            awaiting_dispatcher_question_ids: Array.isArray(message.awaiting_dispatcher_question_ids)
              ? message.awaiting_dispatcher_question_ids.filter((id: unknown): id is string => typeof id === "string")
              : [],
            escalated_question_id: typeof message.escalated_question_id === "string" ? message.escalated_question_id : null,
            escalated_reason: typeof message.escalated_reason === "string" ? message.escalated_reason : null,
          };
          for (const listener of this.dispatchStateListeners) {
            listener(state);
          }
        }
        break;
      }
      case "terminal_output": {
        if (typeof message.terminal_id === "string" && typeof message.data === "string") {
          for (const listener of this.terminalOutputListeners) {
            listener(message.terminal_id, message.data);
          }
        }
        break;
      }
      case "terminal_exit": {
        if (typeof message.terminal_id === "string") {
          for (const listener of this.terminalExitListeners) {
            listener(message.terminal_id);
          }
        }
        break;
      }
      case "error": {
        if (typeof message.detail === "string") {
          this.emitBridgeError(message.detail);
        }
        break;
      }
    }
  }

  private handleDisconnect(conn: WebSocketConnection, reason: string): void {
    if (this.socket !== conn) return;
    this.socket = null;
    this.outboundGzip = false;
    this.connectPromise = null;
    for (const [, pending] of this.pendingRpcs) {
      pending.reject(new Error(reason));
    }
    this.pendingRpcs.clear();
    if (this.disposed || this.selftest) {
      this.setConnectionState("disconnected", reason);
      if (!this.disposed && reason !== "daemon connection closed") {
        this.emitBridgeError(reason);
      }
      return;
    }
    this.setConnectionState("reconnecting", reason);
    void this.reconnectLoop(reason);
  }

  private async reconnectLoop(initialReason: string): Promise<void> {
    const generation = this.targetGeneration;
    let lastError = initialReason;
    for (const ms of RECONNECT_BACKOFF_MS) {
      if (this.disposed || generation !== this.targetGeneration) return;
      await delay(ms);
      if (this.disposed || generation !== this.targetGeneration) return;
      try {
        const conn = await this.openActiveTargetSocket();
        if (this.disposed || generation !== this.targetGeneration) {
          try {
            await conn.close();
          } catch {
            // Ignore stale socket close errors.
          }
          return;
        }
        this.socket = conn;
        this.setConnectionState("connected", null);
        this.startReadLoop(conn);
        await this.flushQueuedFrames();
        return;
      } catch (error) {
        lastError = error instanceof Error ? error.message : String(error);
      }
    }
    if (generation === this.targetGeneration) {
      this.setConnectionState("disconnected", lastError);
      this.emitBridgeError(lastError);
    }
  }

  private deliverEvents(encoded: string): void {
    if (this.eventListeners.size === 0) {
      this.bufferedEventBatches.push(encoded);
      return;
    }
    for (const listener of this.eventListeners) listener(encoded);
  }

  private deliverPluginEvent(payload: string): void {
    if (this.pluginListeners.size === 0) {
      this.bufferedPluginEvents.push(payload);
      return;
    }
    for (const listener of this.pluginListeners) listener(payload);
  }

  private emitBridgeError(detail: string): void {
    this.deliverEvents(JSON.stringify([{ BridgeError: { detail } }]));
  }

  async rpc<T = unknown>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    await this.ensureConnected();
    const id = `rpc-${++this.rpcSeq}`;
    return new Promise<T>((resolve, reject) => {
      this.pendingRpcs.set(id, {
        resolve: resolve as (value: unknown) => void,
        reject,
      });
      this.enqueueFrame(JSON.stringify({ kind: "rpc", id, method, params }));
    });
  }

  /**
   * Execute an RPC against the local pig-daemon even when the active session
   * target is switched to a remote device over pig-relay.
   */
  async localRpc<T = unknown>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    if (this.target.kind === "local") {
      return this.rpc<T>(method, params);
    }
    const endpoint = this.localEndpoint ?? (await this.readEndpointFile());
    if (!endpoint) {
      throw new Error("local pig-daemon endpoint is unavailable");
    }
    const conn = await websocket.connect(`ws://${endpoint.address}/`, {
      headers: {
        Authorization: `Bearer ${endpoint.token}`,
        [WS_COMPRESSION_HEADER]: WS_COMPRESSION_GZIP,
      },
    });
    const id = `local-rpc-${++this.rpcSeq}`;
    try {
      await conn.write(JSON.stringify({ kind: "subscribe", after: null }));
      await conn.write(JSON.stringify({ kind: "rpc", id, method, params }));
      while (true) {
        const frame = await conn.read();
        if (frame === null) {
          throw new Error("local pig-daemon closed before RPC replied");
        }
        const message = JSON.parse(decodeWireFrame(frame)) as Record<string, any>;
        if (message.kind === "rpc_result" && message.id === id) {
          if (typeof message.error === "string" && message.error.length > 0) {
            throw new Error(message.error);
          }
          return message.result as T;
        }
      }
    } finally {
      try {
        await conn.close();
      } catch {
        // Ignore close errors.
      }
    }
  }

  relayStatus(): Promise<RelayConnectionStatus> {
    return this.localRpc<RelayConnectionStatus>("relay.status");
  }

  relayProviders(relayUrl: string): Promise<RelayAuthProviders> {
    return this.localRpc<RelayAuthProviders>("relay.providers", {
      relay_url: relayUrl,
    });
  }

  relayRegister(
    relayUrl: string,
    username: string,
    password: string,
    deviceName?: string,
  ): Promise<RelayConnectionStatus> {
    return this.localRpc<RelayConnectionStatus>("relay.register", {
      relay_url: relayUrl,
      username,
      password,
      ...(deviceName ? { device_name: deviceName } : {}),
    });
  }

  relayLogin(
    relayUrl: string,
    username: string,
    password: string,
    deviceName?: string,
  ): Promise<RelayConnectionStatus> {
    return this.localRpc<RelayConnectionStatus>("relay.login", {
      relay_url: relayUrl,
      username,
      password,
      ...(deviceName ? { device_name: deviceName } : {}),
    });
  }

  relayDeviceStart(relayUrl: string, deviceName?: string): Promise<DeviceCodeStartResponse> {
    return this.localRpc<DeviceCodeStartResponse>("relay.device_start", {
      relay_url: relayUrl,
      ...(deviceName ? { device_name: deviceName } : {}),
    });
  }

  relayDevicePoll(
    relayUrl: string,
    deviceCode: string,
    deviceName?: string,
  ): Promise<DeviceCodePollResult> {
    return this.localRpc<DeviceCodePollResult>("relay.device_poll", {
      relay_url: relayUrl,
      device_code: deviceCode,
      ...(deviceName ? { device_name: deviceName } : {}),
    });
  }

  relayApproveCode(userCode: string): Promise<boolean> {
    return this.localRpc<boolean>("relay.approve_code", { user_code: userCode });
  }

  relayLogout(): Promise<RelayConnectionStatus> {
    return this.localRpc<RelayConnectionStatus>("relay.logout");
  }

  relayDevices(): Promise<RelayDeviceInfo[]> {
    return this.localRpc<RelayDeviceInfo[]>("relay.devices");
  }

  relayRevokeDevice(deviceId: string): Promise<boolean> {
    return this.localRpc<boolean>("relay.revoke_device", { device_id: deviceId });
  }

  relaySyncBots(): Promise<Record<string, unknown>> {
    return this.localRpc<Record<string, unknown>>("relay.sync_bots");
  }

  listBots(): Promise<unknown[]> {
    return this.rpc<unknown[]>("bot.list");
  }

  upsertBot(bot: Record<string, unknown>): Promise<boolean> {
    return this.rpc<boolean>("bot.upsert", { bot });
  }

  deleteBot(botId: string): Promise<boolean> {
    return this.rpc<boolean>("bot.delete", { bot_id: botId });
  }

  inspectBotMemory(botId: string): Promise<unknown> {
    return this.rpc<unknown>("bot.memory.inspect", { bot_id: botId });
  }

  saveBotMemory(botId: string, path: string, content: string): Promise<unknown> {
    return this.rpc<unknown>("bot.memory.save", { bot_id: botId, path, content });
  }

  deleteBotMemory(botId: string, path: string): Promise<boolean> {
    return this.rpc<boolean>("bot.memory.delete", { bot_id: botId, path });
  }

  listBotSkills(botId: string): Promise<unknown[]> {
    return this.rpc<unknown[]>("bot.skills.list", { bot_id: botId });
  }

  saveBotSkill(
    botId: string,
    dirName: string,
    markdown: string,
    create: boolean,
  ): Promise<unknown> {
    return this.rpc<unknown>("bot.skills.save", {
      bot_id: botId,
      dir_name: dirName,
      markdown,
      create,
    });
  }

  deleteBotSkill(botId: string, dirName: string): Promise<boolean> {
    return this.rpc<boolean>("bot.skills.delete", { bot_id: botId, dir_name: dirName });
  }

  setBotSkillEnabled(botId: string, path: string, enabled: boolean): Promise<boolean> {
    return this.rpc<boolean>("bot.skills.set_enabled", { bot_id: botId, path, enabled });
  }

  listBotParticipations(botId: string, limit = 20): Promise<{ bot_id: string; participations: BotParticipation[] }> {
    return this.rpc<{ bot_id: string; participations: BotParticipation[] }>("bot.participations", {
      bot_id: botId,
      limit,
    });
  }

  invokeProjectExpert(
    sessionId: string,
    botId: string,
    prompt: string,
    files: string[],
  ): Promise<unknown> {
    return this.rpc<unknown>("session.invoke_expert", {
      session_id: sessionId,
      bot_id: botId,
      prompt,
      files,
    });
  }

  cancelProjectExpert(expertSessionId: string): Promise<boolean> {
    return this.rpc<boolean>("session.cancel_expert", {
      expert_session_id: expertSessionId,
    });
  }

  takeOverDispatch(sessionId: string): Promise<boolean> {
    return this.rpc<boolean>("dispatch.take_over", {
      session_id: sessionId,
    });
  }

  listRoutines(params: {
    bot_id?: string | null;
    cwd?: string | null;
    team_channel_id?: string | null;
    project_only?: boolean;
  }): Promise<unknown[]> {
    return this.rpc<unknown[]>("routine.list", params);
  }

  upsertRoutine(routine: Record<string, unknown>): Promise<unknown> {
    return this.rpc<unknown>("routine.upsert", { routine });
  }

  toggleRoutine(routineId: string, enabled: boolean): Promise<unknown> {
    return this.rpc<unknown>("routine.toggle", { routine_id: routineId, enabled });
  }

  deleteRoutine(routineId: string): Promise<boolean> {
    return this.rpc<boolean>("routine.delete", { routine_id: routineId });
  }

  runRoutineNow(routineId: string): Promise<unknown> {
    return this.rpc<unknown>("routine.run_now", { routine_id: routineId });
  }

  listRoutineRuns(routineId: string, limit = 30): Promise<unknown[]> {
    return this.rpc<unknown[]>("routine.runs", { routine_id: routineId, limit });
  }

  listRecentRoutineRuns(limit = 50): Promise<unknown[]> {
    return this.rpc<unknown[]>("routine.runs_recent", { limit });
  }

  listTeamChannels(): Promise<unknown[]> {
    return this.rpc<unknown[]>("team.channel.list");
  }

  upsertTeamChannel(channel: Record<string, unknown>): Promise<unknown> {
    return this.rpc<unknown>("team.channel.upsert", { channel });
  }

  deleteTeamChannel(channelId: string): Promise<boolean> {
    return this.rpc<boolean>("team.channel.delete", { channel_id: channelId });
  }

  listTeamThreads(channelId: string): Promise<unknown[]> {
    return this.rpc<unknown[]>("team.thread.list", { channel_id: channelId });
  }

  createTeamThread(channelId: string, title?: string): Promise<unknown> {
    return this.rpc<unknown>("team.thread.create", {
      channel_id: channelId,
      ...(title ? { title } : {}),
    });
  }

  renameTeamThread(threadId: string, title: string): Promise<unknown> {
    return this.rpc<unknown>("team.thread.rename", { thread_id: threadId, title });
  }

  deleteTeamThread(threadId: string): Promise<boolean> {
    return this.rpc<boolean>("team.thread.delete", { thread_id: threadId });
  }

  listTeamMessages(channelId: string, limit = 100, threadId?: string | null): Promise<unknown[]> {
    return this.rpc<unknown[]>("team.message.list", {
      channel_id: channelId,
      limit,
      ...(threadId ? { thread_id: threadId } : {}),
    });
  }

  searchTeamMessages(query: string, limit = 25): Promise<unknown[]> {
    return this.rpc<unknown[]>("team.message.search", { query, limit });
  }

  sendTeamMessage(
    channelId: string,
    content: string,
    options?: {
      threadId?: string | null;
      replyToMessageId?: string | null;
      images?: unknown[];
      wait?: boolean;
    },
  ): Promise<unknown> {
    return this.rpc<unknown>("team.message.send", {
      channel_id: channelId,
      content,
      ...(options?.threadId ? { thread_id: options.threadId } : {}),
      ...(options?.replyToMessageId ? { reply_to_message_id: options.replyToMessageId } : {}),
      ...(options?.images && options.images.length > 0 ? { images: options.images } : {}),
      ...(options?.wait !== undefined ? { wait: options.wait } : {}),
    });
  }

  stopTeamChannel(channelId: string, threadId?: string | null): Promise<boolean> {
    return this.rpc<boolean>("team.stop", {
      channel_id: channelId,
      ...(threadId ? { thread_id: threadId } : {}),
    });
  }

  listTasks(channelId: string): Promise<unknown[]> {
    return this.rpc<unknown[]>("task.list", { channel_id: channelId });
  }

  listAllTasks(): Promise<unknown[]> {
    return this.rpc<unknown[]>("task.list_all", {});
  }

  upsertTask(task: Record<string, unknown>, statusNote?: string): Promise<unknown> {
    return this.rpc<unknown>("task.upsert", {
      task,
      ...(statusNote?.trim() ? { status_note: statusNote.trim() } : {}),
    });
  }

  deleteTask(taskId: string): Promise<boolean> {
    return this.rpc<boolean>("task.delete", { task_id: taskId });
  }

  dispatchTask(params: {
    task_id: string;
    force_handoff?: boolean;
    resume_existing_session?: boolean;
    feedback_note?: string;
    attachments?: unknown[];
    keep_status?: boolean;
    steer_if_running?: boolean;
    repo_path?: string;
    permissions?: unknown;
  }): Promise<unknown> {
    return this.rpc<unknown>("task.dispatch", params);
  }

  listTaskComments(taskId: string): Promise<unknown[]> {
    return this.rpc<unknown[]>("task.comments.list", { task_id: taskId });
  }

  addTaskComment(
    taskId: string,
    content: string,
    attachments: unknown[] = [],
    notifyChannel = false,
    authorKind?: "human" | "bot" | "system",
  ): Promise<unknown> {
    return this.rpc<unknown>("task.comments.add", {
      task_id: taskId,
      content,
      attachments,
      notify_channel: notifyChannel,
      ...(authorKind ? { author_kind: authorKind } : {}),
    });
  }

  deleteTaskComment(commentId: string): Promise<boolean> {
    return this.rpc<boolean>("task.comments.delete", { comment_id: commentId });
  }

  uploadTaskAttachment(name: string, mime: string, dataBase64: string): Promise<unknown> {
    return this.rpc<unknown>("task.attachment.upload", {
      name,
      mime,
      data_base64: dataBase64,
    });
  }

  importTaskAttachmentPath(path: string): Promise<unknown> {
    return this.rpc<unknown>("task.attachment.import_path", { path });
  }

  teamTaskAttachmentDataUrl(path: string, mime?: string): Promise<string> {
    return this.rpc<string>("task.attachment.data_url", {
      path,
      ...(mime ? { mime } : {}),
    });
  }

  prepareTaskWorktree(params: {
    task_id: string;
    repo_path?: string;
    base_ref?: string;
    session_id?: string;
    bot_id?: string;
  }): Promise<unknown> {
    return this.rpc<unknown>("task.prepare_worktree", params);
  }

  getTaskWorktreeStatus(taskId: string): Promise<unknown> {
    return this.rpc<unknown>("task.worktree_status", { task_id: taskId });
  }

  getTaskWorktreeDiff(taskId: string, path: string): Promise<unknown> {
    return this.rpc<unknown>("task.worktree_diff", { task_id: taskId, path });
  }

  acceptTaskReview(params: {
    task_id: string;
    action: "merge_and_cleanup" | "keep_branch" | "done_only";
    commit_message?: string;
  }): Promise<unknown> {
    return this.rpc<unknown>("task.review_accept", params);
  }

  inspectTeamMemory(channelId: string): Promise<unknown> {
    return this.rpc<unknown>("team.memory.inspect", { channel_id: channelId });
  }

  saveTeamMemory(channelId: string, path: string, content: string): Promise<unknown> {
    return this.rpc<unknown>("team.memory.save", { channel_id: channelId, path, content });
  }

  deleteTeamMemory(channelId: string, path: string): Promise<boolean> {
    return this.rpc<boolean>("team.memory.delete", { channel_id: channelId, path });
  }

  listAssignments(channelId?: string | null, limit = 30): Promise<unknown[]> {
    return this.rpc<unknown[]>("assignment.list", {
      ...(channelId ? { channel_id: channelId } : {}),
      limit,
    });
  }

  listAssignmentEvents(assignmentId: string): Promise<unknown[]> {
    return this.rpc<unknown[]>("assignment.events", { assignment_id: assignmentId });
  }

  worktreeList(repoRoot?: string | null): Promise<unknown[]> {
    return this.rpc<unknown[]>("worktree.list", {
      ...(repoRoot ? { repo_root: repoRoot } : {}),
    });
  }

  worktreeCreate(params: {
    repo_path: string;
    task?: string;
    base_ref?: string;
    session_id?: string;
    bot_id?: string;
  }): Promise<unknown> {
    return this.rpc<unknown>("worktree.create", params);
  }

  worktreeMerge(id: string, commitMessage?: string, cleanup = true): Promise<unknown> {
    return this.rpc<unknown>("worktree.merge", {
      id,
      ...(commitMessage ? { commit_message: commitMessage } : {}),
      cleanup,
    });
  }

  worktreeDiscard(id: string, deleteBranch = true): Promise<boolean> {
    return this.rpc<boolean>("worktree.discard", { id, delete_branch: deleteBranch });
  }

  worktreeDiff(id: string, path: string): Promise<unknown> {
    return this.rpc<unknown>("worktree.diff", { id, path });
  }

  worktreePrune(repoRoot?: string | null, deleteBranches = true): Promise<unknown> {
    return this.rpc<unknown>("worktree.prune", {
      ...(repoRoot ? { repo_root: repoRoot } : {}),
      delete_branches: deleteBranches,
    });
  }

  gitStage(cwd: string, paths: string[], remoteDeviceId?: string | null): Promise<{ ok: boolean }> {
    return this.rpc<{ ok: boolean }>("git.stage", {
      cwd,
      paths,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitUnstage(cwd: string, paths: string[], remoteDeviceId?: string | null): Promise<{ ok: boolean }> {
    return this.rpc<{ ok: boolean }>("git.unstage", {
      cwd,
      paths,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitDiscard(cwd: string, paths: string[], remoteDeviceId?: string | null): Promise<{ ok: boolean }> {
    return this.rpc<{ ok: boolean }>("git.discard", {
      cwd,
      paths,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitCommit(cwd: string, message: string, remoteDeviceId?: string | null): Promise<unknown> {
    return this.rpc<unknown>("git.commit", {
      cwd,
      message,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitPush(cwd: string, remoteDeviceId?: string | null): Promise<unknown> {
    return this.rpc<unknown>("git.push", {
      cwd,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitFetch(cwd: string, remoteDeviceId?: string | null): Promise<unknown> {
    return this.rpc<unknown>("git.fetch", {
      cwd,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitPull(cwd: string, rebase = false, remoteDeviceId?: string | null): Promise<unknown> {
    return this.rpc<unknown>("git.pull", {
      cwd,
      rebase,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitCreateBranch(
    cwd: string,
    name: string,
    startPoint?: string | null,
    remoteDeviceId?: string | null,
  ): Promise<{ branch: string }> {
    return this.rpc<{ branch: string }>("git.create_branch", {
      cwd,
      name,
      ...(startPoint ? { start_point: startPoint } : {}),
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitDeleteBranch(cwd: string, name: string, remoteDeviceId?: string | null): Promise<{ ok: boolean }> {
    return this.rpc<{ ok: boolean }>("git.delete_branch", {
      cwd,
      name,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitDraftPr(cwd: string, remoteDeviceId?: string | null): Promise<unknown> {
    return this.rpc<unknown>("git.draft_pr", {
      cwd,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitCreatePr(
    cwd: string,
    input: { title: string; body: string; base?: string | null; draft?: boolean; push_if_needed?: boolean },
    remoteDeviceId?: string | null,
  ): Promise<unknown> {
    return this.rpc<unknown>("git.create_pr", {
      cwd,
      title: input.title,
      body: input.body,
      ...(input.base ? { base: input.base } : {}),
      draft: input.draft ?? false,
      push_if_needed: input.push_if_needed ?? true,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitDraftCommitMessage(cwd: string, remoteDeviceId?: string | null): Promise<{ message: string }> {
    return this.rpc<{ message: string }>("git.draft_commit_message", {
      cwd,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitPrStatus(cwd: string, remoteDeviceId?: string | null): Promise<unknown> {
    return this.rpc<unknown>("git.pr_status", {
      cwd,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  gitPrFailedLogs(cwd: string, remoteDeviceId?: string | null): Promise<unknown> {
    return this.rpc<unknown>("git.pr_failed_logs", {
      cwd,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  send(opJson: string): void {
    const op = JSON.parse(opJson) as Record<string, unknown>;
    if (op && typeof op === "object" && "OpenSession" in op) {
      const payload = op.OpenSession as { session_id?: string } | null;
      if (payload?.session_id) this.activeSessionId = payload.session_id;
    }
    this.enqueueFrame(JSON.stringify({ kind: "op", op }));
  }

  openSession(sessionId: string): void {
    this.activeSessionId = sessionId;
    this.enqueueFrame(JSON.stringify({ kind: "op", op: { OpenSession: { session_id: sessionId } } }));
  }

  sandboxStatus(): Promise<Record<string, unknown>> {
    return this.rpc<Record<string, unknown>>("system.sandbox_status");
  }

  lspStatus(): Promise<unknown[]> {
    return this.rpc<unknown[]>("system.lsp_status");
  }

  processSample(): Promise<Record<string, unknown>> {
    return this.rpc<Record<string, unknown>>("system.process_sample");
  }

  highlight(code: string, language: string): Promise<Array<{ start: number; end: number; token: string }>> {
    return this.rpc("code.highlight", { code, language });
  }

  hasLiveSocket(): boolean {
    return this.socket !== null;
  }

  searchSessionContent(query: string): Promise<unknown[]> {
    return this.rpc<unknown[]>("session.search_content", { query });
  }

  usageReport(params: Record<string, unknown>): Promise<unknown> {
    return this.rpc<unknown>("usage.report", params);
  }

  usageRequestLog(params: Record<string, unknown>): Promise<unknown> {
    return this.rpc<unknown>("usage.request_log", params);
  }

  providerPresetsList(refresh = false): Promise<{
    presets: unknown[] | null;
    source: "remote" | "cache" | "builtin";
    fetched_at: number | null;
    error: string | null;
  }> {
    return this.rpc("provider_presets.list", refresh ? { refresh: true } : {});
  }

  permissionsRead(cwd?: string | null): Promise<unknown> {
    return this.rpc<unknown>("permissions.read", {
      ...(cwd ? { cwd } : {}),
    });
  }

  permissionsSave(allow: string[], deny: string[]): Promise<unknown> {
    return this.rpc<unknown>("permissions.save", { allow, deny });
  }

  agentsList(cwd?: string | null): Promise<unknown> {
    return this.rpc<unknown>("agents.list", {
      ...(cwd ? { cwd } : {}),
    });
  }

  agentsSave(payload: Record<string, unknown>, cwd?: string | null): Promise<unknown> {
    return this.rpc<unknown>("agents.save", {
      ...payload,
      ...(cwd ? { cwd } : {}),
    });
  }

  agentsDelete(scope: "user" | "project", name: string, cwd?: string | null): Promise<unknown> {
    return this.rpc<unknown>("agents.delete", {
      scope,
      name,
      ...(cwd ? { cwd } : {}),
    });
  }

  agentsSetOverride(
    name: string,
    model: string | null,
    thoughtLevel: string | null,
    cwd?: string | null,
  ): Promise<unknown> {
    return this.rpc<unknown>("agents.set_override", {
      name,
      model,
      thought_level: thoughtLevel,
      ...(cwd ? { cwd } : {}),
    });
  }

  readFile(
    path: string,
    cwd: string,
    remoteDeviceId?: string | null,
  ): Promise<{ content: string; truncated: boolean }> {
    return this.rpc("fs.read_file", {
      path,
      cwd,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  listDirectory(
    path?: string | null,
    includeFiles = false,
    remoteDeviceId?: string | null,
  ): Promise<DirectoryListing> {
    return this.rpc("fs.list_directory", {
      ...(path ? { path } : {}),
      include_files: includeFiles,
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  sessionImageSource(sessionId: string, imageNumber: number): Promise<string> {
    return this.rpc<string>("session.image_source", {
      session_id: sessionId,
      image_number: imageNumber,
    });
  }

  sessionImage(sessionId: string, imageNumber: number): Promise<{ bytes: number[]; mime: string }> {
    return this.rpc("session.image", {
      session_id: sessionId,
      image_number: imageNumber,
    });
  }

  openTerminal(
    cwd: string,
    shell: string | null,
    remoteDeviceId?: string | null,
  ): Promise<TerminalInfo> {
    return this.rpc<TerminalInfo>("terminal.open", {
      cwd,
      ...(shell ? { shell } : {}),
      ...(remoteDeviceId ? { remote_device_id: remoteDeviceId } : {}),
    });
  }

  writeTerminal(terminalId: string, data: string): Promise<boolean> {
    return this.rpc<boolean>("terminal.write", { terminal_id: terminalId, data });
  }

  resizeTerminal(terminalId: string, cols: number, rows: number): Promise<boolean> {
    return this.rpc<boolean>("terminal.resize", { terminal_id: terminalId, cols, rows });
  }

  closeTerminal(terminalId: string): Promise<boolean> {
    return this.rpc<boolean>("terminal.close", { terminal_id: terminalId });
  }

  syncPlugins(): Promise<boolean> {
    return this.rpc<boolean>("plugin.sync");
  }

  setPluginEnabled(pkg: string, digest: string, enabled: boolean): Promise<boolean> {
    return this.rpc<boolean>("plugin.set_enabled", { package: pkg, digest, enabled });
  }

  installPlugin(
    packagePath: string,
    rootPath: string,
    options?: {
      readonly packageFile?: { readonly name?: string; readonly base64: string } | null;
      readonly rootFile?: { readonly name?: string; readonly base64: string } | null;
    },
  ): Promise<unknown> {
    const params: Record<string, unknown> = {};
    if (options?.packageFile?.base64) {
      params.package_base64 = options.packageFile.base64;
      if (options.packageFile.name) params.package_name = options.packageFile.name;
    } else {
      params.package = packagePath;
    }
    if (options?.rootFile?.base64) {
      params.root_base64 = options.rootFile.base64;
      if (options.rootFile.name) params.root_name = options.rootFile.name;
    } else {
      params.root = rootPath;
    }
    return this.rpc("plugin.install", params);
  }

  uninstallPlugin(pkg: string, digest: string): Promise<boolean> {
    return this.rpc<boolean>("plugin.uninstall", { package: pkg, digest });
  }

  retryPlugin(pkg: string, digest: string): Promise<boolean> {
    return this.rpc<boolean>("plugin.retry", { package: pkg, digest });
  }

  setPluginLocale(locale: string): Promise<boolean> {
    return this.rpc<boolean>("plugin.set_locale", { locale });
  }

  dispatchPluginCommand(instance: string, command: string): Promise<boolean> {
    return this.rpc<boolean>("plugin.dispatch_command", { instance, command });
  }

  invokePluginUi<T = unknown>(pkg: string, method: string, params?: unknown): Promise<T> {
    return this.rpc<T>("plugin.ui_invoke", {
      package: pkg,
      method,
      params: params ?? null,
    });
  }

  loadThemes(packagesJson: string): Promise<{ themes: unknown[]; errors: string[] }> {
    return this.rpc("plugin.load_themes", { packages: packagesJson });
  }

  marketplaceCatalog(indexUrl?: string | null): Promise<unknown> {
    return this.rpc("plugin.marketplace_catalog", indexUrl ? { index_url: indexUrl } : {});
  }

  marketplaceSources(): Promise<unknown[]> {
    return this.rpc<unknown[]>("plugin.marketplace_sources");
  }

  previewMarketplace(indexUrl: string): Promise<unknown> {
    return this.rpc("plugin.preview_marketplace", { index_url: indexUrl });
  }

  addMarketplace(previewJson: string): Promise<unknown[]> {
    return this.rpc<unknown[]>("plugin.add_marketplace", { preview: previewJson });
  }

  removeMarketplace(id: string): Promise<unknown[]> {
    return this.rpc<unknown[]>("plugin.remove_marketplace", { id });
  }

  installMarketplacePlugin(
    packageJson: string,
    indexUrl?: string | null,
    root?: string | null,
  ): Promise<unknown> {
    return this.rpc("plugin.install_marketplace", {
      package: packageJson,
      ...(indexUrl ? { index_url: indexUrl } : {}),
      ...(root ? { root } : {}),
    });
  }

  listRemoteDevices(): Promise<RemoteDeviceRecord[]> {
    return this.rpc<RemoteDeviceRecord[]>("remote_devices.list");
  }

  discoverRemoteDevices(): Promise<RemoteDiscoveryResult> {
    return this.rpc<RemoteDiscoveryResult>("remote_devices.discover");
  }

  addRemoteDevice(input: RemoteDeviceInput): Promise<RemoteDeviceRecord> {
    return this.rpc<RemoteDeviceRecord>("remote_devices.add", input as unknown as Record<string, unknown>);
  }

  updateRemoteDevice(input: RemoteDeviceInput): Promise<RemoteDeviceRecord> {
    return this.rpc<RemoteDeviceRecord>("remote_devices.update", input as unknown as Record<string, unknown>);
  }

  deleteRemoteDevice(id: string): Promise<boolean> {
    return this.rpc<boolean>("remote_devices.delete", { id });
  }

  connectRemoteDevice(id: string): Promise<RemoteDeviceRecord> {
    return this.rpc<RemoteDeviceRecord>("remote_devices.connect", { id });
  }

  mcpList(cwd?: string | null): Promise<McpServerRecord[]> {
    return this.rpc<McpServerRecord[]>("mcp.list", cwd ? { cwd } : {});
  }

  mcpUpsert(input: McpServerUpsertInput): Promise<McpServerRecord> {
    return this.rpc<McpServerRecord>("mcp.upsert", input as unknown as Record<string, unknown>);
  }

  mcpDelete(name: string): Promise<boolean> {
    return this.rpc<boolean>("mcp.delete", { name });
  }

  mcpSetDisabled(name: string, disabled: boolean): Promise<McpServerRecord> {
    return this.rpc<McpServerRecord>("mcp.set_disabled", { name, disabled });
  }

  lanStatus(): Promise<LanConnectionStatus> {
    return this.localRpc<LanConnectionStatus>("lan.status");
  }

  lanEnable(port?: number | null): Promise<LanConnectionStatus> {
    return this.localRpc<LanConnectionStatus>("lan.enable", port ? { port } : {});
  }

  lanDisable(): Promise<LanConnectionStatus> {
    return this.localRpc<LanConnectionStatus>("lan.disable");
  }

  lanRotateToken(): Promise<LanConnectionStatus> {
    return this.localRpc<LanConnectionStatus>("lan.rotate_token");
  }

  workspaceContextInfo(cwd?: string | null): Promise<WorkspaceContextInfo> {
    return this.rpc<WorkspaceContextInfo>("workspace.context_info", cwd ? { cwd } : {});
  }

  dispose(): void {
    this.disposed = true;
    const socket = this.socket;
    this.socket = null;
    if (socket) {
      void socket.close().catch(() => {});
    }
    this.localHost?.dispose();
    if (activeClient === this) activeClient = null;
  }
}
