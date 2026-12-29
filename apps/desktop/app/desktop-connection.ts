import process from "process";
import { Storage, openUrl, platform, signal } from "nsh";
import { OAuth2 } from "nsh-oauth2";
import {
  NATIVE_OAUTH_CALLBACK_SCHEME,
  SecretVault,
  isEmptySecrets,
  parseOAuthCallbackUrl,
  relayExchangeOAuthCodeDirect,
  relayOAuthStartUrl,
  type ConnectionSecrets,
  type DaemonTarget,
  type RelayAuthProviders,
  type RelayAuthSession,
  type RelayDeviceInfo,
} from "../../../packages/client-core";
import {
  appendOAuthProviderHint,
  isDaemonDevice,
  parsePairingUri,
  relayFetchDevicesDirect,
  relayFetchProvidersDirect,
  relayLoginDirect,
  relayPollDeviceCodeDirect,
  relayRegisterDirect,
  relayStartDeviceCodeDirect,
} from "../../../packages/client-core/relay-client";
import { probeRunningLocalDaemon } from "./daemon-client";
import type { AgentStore } from "./store";

export interface SavedDesktopLanHost {
  id: string;
  name: string;
  url: string;
  token: string;
  addedAtMs: number;
}

export interface DesktopBrowserPairing {
  relayUrl: string;
  deviceName: string;
  deviceCode: string;
  userCode: string;
  verificationUri: string;
  intervalSecs: number;
}

export type DesktopConnectionMode = "none" | "local" | "remote" | "lan";
export type DesktopStartupMode = "ask" | "local";

type PersistedDesktopRelayMeta = Omit<RelayAuthSession, "sessionToken">;
type PersistedDesktopLanHostMeta = Omit<SavedDesktopLanHost, "token">;
type PersistedDesktopTargetMeta =
  | { kind: "remote"; relayUrl: string; deviceId: string; deviceName: string }
  | { kind: "lan"; url: string; deviceName: string };

interface PersistedDesktopConnection {
  startupMode?: DesktopStartupMode;
  relaySession?: PersistedDesktopRelayMeta | null;
  lanHosts?: PersistedDesktopLanHostMeta[];
  lastRemoteTarget?: PersistedDesktopTargetMeta | null;
}

interface HydratedDesktopConnection {
  startupMode?: DesktopStartupMode;
  relaySession?: RelayAuthSession | null;
  lanHosts?: SavedDesktopLanHost[];
  lastRemoteTarget?: Extract<DaemonTarget, { kind: "remote" | "lan" }> | null;
}

const STORAGE_KEY = "pigcode.desktop.connection.v2";
const SECRETS_KEY = "pigcode.desktop.secrets.v1";

function defaultDesktopClientName(): string {
  const host = (process.env.COMPUTERNAME || process.env.HOSTNAME || "").trim();
  if (host) return `${host} (Desktop)`;
  return "Pig Code Desktop";
}

function desktopOsName(): string {
  if (platform.os === "macos") return "macos";
  if (platform.os === "windows") return "windows";
  return "linux";
}

export class DesktopConnectionController {
  readonly store: AgentStore;
  readonly phase = signal<"probing" | "connected" | "picker">("probing");
  readonly mode = signal<DesktopConnectionMode>("none");
  readonly startupMode = signal<DesktopStartupMode>("ask");
  readonly pickerOpen = signal(false);
  readonly pickerTab = signal<"local" | "relay" | "lan" | null>(null);
  readonly localDaemonRunning = signal(false);
  readonly clientRelaySession = signal<RelayAuthSession | null>(null);
  readonly clientRelayDevices = signal<RelayDeviceInfo[]>([]);
  readonly clientRelayProviders = signal<RelayAuthProviders | null>(null);
  readonly clientBrowserPairing = signal<DesktopBrowserPairing | null>(null);
  readonly lanHosts = signal<SavedDesktopLanHost[]>([]);
  readonly activeLanHost = signal<SavedDesktopLanHost | null>(null);
  readonly busy = signal(false);
  readonly error = signal("");
  private bootstrapped = false;
  private readonly vault: SecretVault;

  constructor(store: AgentStore, options?: { memorySecrets?: boolean }) {
    this.store = store;
    this.vault = new SecretVault({ memoryOnly: options?.memorySecrets });
  }

  private async hydrate(): Promise<HydratedDesktopConnection> {
    try {
      const [raw, storedSecrets] = await Promise.all([
        Storage.getItem(STORAGE_KEY),
        this.vault.readJson<ConnectionSecrets>(SECRETS_KEY),
      ]);
      if (!raw) return {};
      const parsed = JSON.parse(raw) as PersistedDesktopConnection;
      const secrets = storedSecrets ?? {};

      if (parsed.startupMode === "local" || parsed.startupMode === "ask") {
        this.startupMode.set(parsed.startupMode);
      }

      let hydratedRelay: RelayAuthSession | null = null;
      if (parsed.relaySession && secrets.relaySessionToken) {
        hydratedRelay = {
          ...parsed.relaySession,
          sessionToken: secrets.relaySessionToken,
        };
        this.clientRelaySession.set(hydratedRelay);
      }

      const hydratedLanHosts: SavedDesktopLanHost[] = [];
      if (Array.isArray(parsed.lanHosts)) {
        for (const host of parsed.lanHosts) {
          const token = secrets.lanTokens?.[host.url];
          if (token) hydratedLanHosts.push({ ...host, token });
        }
        this.lanHosts.set(hydratedLanHosts);
      }

      let hydratedTarget: Extract<DaemonTarget, { kind: "remote" | "lan" }> | null = null;
      const savedTarget = parsed.lastRemoteTarget;
      if (savedTarget) {
        if (savedTarget.kind === "remote") {
          const sessionToken = hydratedRelay?.sessionToken;
          if (sessionToken) hydratedTarget = { ...savedTarget, sessionToken };
        } else if (savedTarget.kind === "lan") {
          const token = secrets.lanTokens?.[savedTarget.url];
          if (token) hydratedTarget = { ...savedTarget, token };
        }
      }

      return {
        startupMode: parsed.startupMode,
        relaySession: hydratedRelay,
        lanHosts: hydratedLanHosts,
        lastRemoteTarget: hydratedTarget,
      };
    } catch {
      return {};
    }
  }

  private async persist(lastRemoteTarget?: Extract<DaemonTarget, { kind: "remote" | "lan" }> | null): Promise<void> {
    let existingTarget: Extract<DaemonTarget, { kind: "remote" | "lan" }> | null = null;
    if (lastRemoteTarget === undefined) {
      const activeLan = this.activeLanHost();
      const activeDev = this.store.activeDevice();
      const relay = this.clientRelaySession();
      if (this.mode() === "lan" && activeLan) {
        existingTarget = {
          kind: "lan",
          url: activeLan.url,
          token: activeLan.token,
          deviceName: activeLan.name,
        };
      } else if (this.mode() === "remote" && activeDev && relay) {
        existingTarget = {
          kind: "remote",
          relayUrl: relay.relayUrl,
          sessionToken: relay.sessionToken,
          deviceId: activeDev.device_id,
          deviceName: activeDev.name,
        };
      }
    } else {
      existingTarget = lastRemoteTarget;
    }

    const relay = this.clientRelaySession();
    const hosts = this.lanHosts();
    const lanTokens: Record<string, string> = {};
    for (const host of hosts) {
      if (host.token) lanTokens[host.url] = host.token;
    }
    if (existingTarget?.kind === "lan" && existingTarget.token) {
      lanTokens[existingTarget.url] = existingTarget.token;
    }

    const secrets: ConnectionSecrets = {
      ...(relay?.sessionToken ? { relaySessionToken: relay.sessionToken } : {}),
      ...(Object.keys(lanTokens).length > 0 ? { lanTokens } : {}),
    };

    const relayMeta: PersistedDesktopRelayMeta | null = relay
      ? {
          relayUrl: relay.relayUrl,
          userId: relay.userId,
          username: relay.username,
          displayName: relay.displayName,
          avatarUrl: relay.avatarUrl,
          deviceId: relay.deviceId,
          deviceName: relay.deviceName,
        }
      : null;
    const lanHostsMeta: PersistedDesktopLanHostMeta[] = hosts.map(({ token: _token, ...meta }) => meta);
    const targetMeta: PersistedDesktopTargetMeta | null = !existingTarget
      ? null
      : existingTarget.kind === "remote"
        ? {
            kind: "remote",
            relayUrl: existingTarget.relayUrl,
            deviceId: existingTarget.deviceId,
            deviceName: existingTarget.deviceName,
          }
        : {
            kind: "lan",
            url: existingTarget.url,
            deviceName: existingTarget.deviceName,
          };

    const payload: PersistedDesktopConnection = {
      startupMode: this.startupMode(),
      relaySession: relayMeta,
      lanHosts: lanHostsMeta,
      lastRemoteTarget: targetMeta,
    };
    try {
      await Promise.all([
        this.vault.writeJson(SECRETS_KEY, isEmptySecrets(secrets) ? null : secrets),
        Storage.setItem(STORAGE_KEY, JSON.stringify(payload)),
      ]);
    } catch {
      // Ignore storage failures in restricted environments.
    }
  }

  async setStartupMode(next: DesktopStartupMode): Promise<void> {
    this.startupMode.set(next);
    await this.persist();
  }

  async bootstrap(): Promise<void> {
    if (this.bootstrapped) return;
    this.bootstrapped = true;
    this.phase.set("probing");
    this.error.set("");

    // 1. Check if a local pig-daemon is already running (never spawns one).
    const runningLocal = await probeRunningLocalDaemon();
    if (runningLocal) {
      this.localDaemonRunning.set(true);
      this.mode.set("local");
      this.phase.set("connected");
      this.pickerOpen.set(false);
      this.store.start();
      return;
    }

    // 2. Load saved client-only remote/LAN connections & startup preference.
    const saved = await this.hydrate();
    if (saved.lastRemoteTarget) {
      if (saved.lastRemoteTarget.kind === "remote") {
        const relay = this.clientRelaySession();
        if (relay) {
          await this.refreshClientRelayDevices();
          const devices = this.clientRelayDevices();
          const targetDeviceId = saved.lastRemoteTarget.deviceId;
          const preferred =
            devices.find((d) => d.device_id === targetDeviceId && d.online)
            ?? devices.find((d) => d.online);
          if (preferred) {
            const ok = await this.connectClientRelayDevice(preferred);
            if (ok) return;
          }
        }
      } else if (saved.lastRemoteTarget.kind === "lan") {
        const ok = await this.connectLanHost({
          url: saved.lastRemoteTarget.url,
          token: saved.lastRemoteTarget.token,
          name: saved.lastRemoteTarget.deviceName,
        });
        if (ok) return;
      }
    } else if (saved.relaySession) {
      await this.refreshClientRelayDevices();
      const online = this.clientRelayDevices().find((d) => d.online);
      if (online) {
        const ok = await this.connectClientRelayDevice(online);
        if (ok) return;
      }
    }

    // 3. Honor remembered "auto-start local daemon" preference.
    if (saved.startupMode === "local") {
      const ok = await this.startLocalDaemon(true);
      if (ok) return;
    }

    // 4. Neither local daemon running nor active remote target -> open startup picker.
    this.phase.set("picker");
    this.pickerOpen.set(true);
  }

  openPicker(preferredTab?: "local" | "relay" | "lan"): void {
    this.error.set("");
    this.pickerTab.set(preferredTab ?? null);
    this.pickerOpen.set(true);
  }

  closePicker(): void {
    this.pickerOpen.set(false);
    this.pickerTab.set(null);
    void OAuth2.closeAuthSession().catch(() => {});
  }

  async reconnectOrStart(): Promise<boolean> {
    if (this.mode() === "remote") {
      const device = this.store.activeDevice();
      if (device) return this.connectClientRelayDevice(device);
    }
    if (this.mode() === "lan") {
      const host = this.activeLanHost();
      if (host) return this.connectLanHost(host);
    }
    return this.startLocalDaemon();
  }

  async startLocalDaemon(rememberAutoStart?: boolean): Promise<boolean> {
    this.busy.set(true);
    this.error.set("");
    try {
      if (rememberAutoStart !== undefined) {
        this.startupMode.set(rememberAutoStart ? "local" : "ask");
      }
      this.activeLanHost.set(null);
      this.store.activeDevice.set(null);
      await this.store.connectTarget({ kind: "local" });
      this.localDaemonRunning.set(true);
      this.mode.set("local");
      this.phase.set("connected");
      this.pickerOpen.set(false);
      await this.persist(null);
      void this.store.refreshRelayStatus();
      return true;
    } catch (err) {
      this.error.set(err instanceof Error ? err.message : String(err));
      if (this.phase() !== "connected") {
        this.phase.set("picker");
        this.pickerOpen.set(true);
      }
      return false;
    } finally {
      this.busy.set(false);
    }
  }

  async fetchClientRelayProviders(relayUrl: string): Promise<RelayAuthProviders | null> {
    try {
      const info = await relayFetchProvidersDirect(relayUrl);
      this.clientRelayProviders.set(info);
      return info;
    } catch {
      this.clientRelayProviders.set(null);
      return null;
    }
  }

  async signInClientRelay(
    authMode: "login" | "register",
    relayUrl: string,
    username: string,
    password: string,
  ): Promise<boolean> {
    this.busy.set(true);
    this.error.set("");
    try {
      const deviceName = defaultDesktopClientName();
      const osName = desktopOsName();
      const session = authMode === "register"
        ? await relayRegisterDirect({
            relayUrl,
            username,
            password,
            deviceName,
            os: osName,
            arch: "desktop-client",
            clientOnly: true,
          })
        : await relayLoginDirect({
            relayUrl,
            username,
            password,
            deviceName,
            os: osName,
            arch: "desktop-client",
            clientOnly: true,
          });
      this.clientRelaySession.set(session);
      await this.persist();
      await this.refreshClientRelayDevices();
      const online = this.clientRelayDevices().find((d) => d.online);
      if (online) {
        await this.connectClientRelayDevice(online);
      }
      return true;
    } catch (err) {
      this.error.set(err instanceof Error ? err.message : String(err));
      return false;
    } finally {
      this.busy.set(false);
    }
  }

  async startClientBrowserSignIn(
    relayUrl: string,
    provider?: "google" | "github",
  ): Promise<DesktopBrowserPairing | null> {
    this.busy.set(true);
    this.error.set("");
    try {
      const deviceName = defaultDesktopClientName();
      const challenge = await relayStartDeviceCodeDirect(relayUrl, deviceName, desktopOsName(), true);
      const verificationUri = appendOAuthProviderHint(challenge.verification_uri, provider);
      const active: DesktopBrowserPairing = {
        relayUrl,
        deviceName,
        deviceCode: challenge.device_code,
        userCode: challenge.user_code,
        verificationUri,
        intervalSecs: Math.max(2, challenge.interval_secs || 2),
      };
      this.clientBrowserPairing.set(active);
      void openUrl(verificationUri).catch(() => {});
      return active;
    } catch (err) {
      this.error.set(err instanceof Error ? err.message : String(err));
      return null;
    } finally {
      this.busy.set(false);
    }
  }

  async signInClientRelayOAuth(
    relayUrl: string,
    provider: "google" | "github",
  ): Promise<boolean> {
    this.busy.set(true);
    this.error.set("");
    this.clientBrowserPairing.set(null);
    try {
      const deviceName = defaultDesktopClientName();
      const callbackUrl = await OAuth2.openAuthSession({
        url: relayOAuthStartUrl(relayUrl, provider),
        callbackScheme: NATIVE_OAUTH_CALLBACK_SCHEME,
      });
      if (!callbackUrl) return false;
      const parsed = parseOAuthCallbackUrl(callbackUrl);
      if (parsed.error) {
        this.error.set(parsed.error);
        return false;
      }
      if (!parsed.code) {
        this.error.set("Missing OAuth authorization code");
        return false;
      }
      const session = await relayExchangeOAuthCodeDirect(relayUrl, parsed.code, deviceName);
      this.clientRelaySession.set(session);
      await this.persist();
      await this.refreshClientRelayDevices();
      const online = this.clientRelayDevices().find((d) => d.online);
      if (online) {
        await this.connectClientRelayDevice(online);
      }
      return true;
    } catch (err) {
      const code = (err as { code?: string } | null)?.code;
      if (code === "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM") {
        await this.startClientBrowserSignIn(relayUrl, provider);
        return false;
      }
      this.error.set(err instanceof Error ? err.message : String(err));
      return false;
    } finally {
      this.busy.set(false);
    }
  }

  cancelClientBrowserSignIn(): void {
    this.clientBrowserPairing.set(null);
    void OAuth2.closeAuthSession().catch(() => {});
  }

  async pollClientBrowserSignInOnce(): Promise<"pending" | "expired" | "approved" | "idle"> {
    const active = this.clientBrowserPairing();
    if (!active) return "idle";
    try {
      const res = await relayPollDeviceCodeDirect(
        active.relayUrl,
        active.deviceCode,
        active.deviceName,
      );
      if (res.status === "approved") {
        this.clientBrowserPairing.set(null);
        this.clientRelaySession.set(res.session);
        await this.persist();
        await this.refreshClientRelayDevices();
        const online = this.clientRelayDevices().find((d) => d.online);
        if (online) {
          await this.connectClientRelayDevice(online);
        }
        return "approved";
      }
      if (res.status === "expired") {
        this.clientBrowserPairing.set(null);
        return "expired";
      }
      return "pending";
    } catch {
      return "pending";
    }
  }

  async refreshClientRelayDevices(): Promise<RelayDeviceInfo[]> {
    const session = this.clientRelaySession();
    if (!session) return [];
    try {
      const devices = await relayFetchDevicesDirect(session.relayUrl, session.sessionToken);
      const filtered = devices.filter((d) => isDaemonDevice(d));
      this.clientRelayDevices.set(filtered);
      return filtered;
    } catch (err) {
      this.error.set(err instanceof Error ? err.message : String(err));
      return [];
    }
  }

  async connectClientRelayDevice(device: RelayDeviceInfo): Promise<boolean> {
    const session = this.clientRelaySession();
    if (!session) return false;
    this.busy.set(true);
    this.error.set("");
    const target: Extract<DaemonTarget, { kind: "remote" }> = {
      kind: "remote",
      relayUrl: session.relayUrl,
      sessionToken: session.sessionToken,
      deviceId: device.device_id,
      deviceName: device.name,
    };
    try {
      this.activeLanHost.set(null);
      this.store.activeDevice.set(device);
      await this.store.connectTarget(target);
      this.mode.set("remote");
      this.phase.set("connected");
      this.pickerOpen.set(false);
      await this.persist(target);
      return true;
    } catch (err) {
      this.error.set(err instanceof Error ? err.message : String(err));
      if (this.mode() === "none") {
        this.store.activeDevice.set(null);
      }
      return false;
    } finally {
      this.busy.set(false);
    }
  }

  async signOutClientRelay(): Promise<void> {
    const wasRemote = this.mode() === "remote" && !this.localDaemonRunning();
    this.clientRelaySession.set(null);
    this.clientRelayDevices.set([]);
    this.clientBrowserPairing.set(null);
    if (wasRemote) {
      this.store.activeDevice.set(null);
      await this.store.disconnect();
      this.mode.set("none");
      this.phase.set("picker");
      this.pickerOpen.set(true);
    }
    await this.persist(wasRemote ? null : undefined);
  }

  async connectLanHost(params: { url: string; token: string; name?: string }): Promise<boolean> {
    const url = params.url.trim();
    const token = params.token.trim();
    if (!url || !token) return false;
    const name = params.name?.trim() || url.replace(/^wss?:\/\//i, "").replace(/\/.*$/, "");
    const host: SavedDesktopLanHost = {
      id: `lan-${url}`,
      name,
      url,
      token,
      addedAtMs: Date.now(),
    };
    const target: Extract<DaemonTarget, { kind: "lan" }> = {
      kind: "lan",
      url,
      token,
      deviceName: name,
    };
    this.busy.set(true);
    this.error.set("");
    try {
      this.lanHosts.update((list) => [host, ...list.filter((item) => item.url !== url)]);
      this.store.activeDevice.set(null);
      this.activeLanHost.set(host);
      await this.store.connectTarget(target);
      this.mode.set("lan");
      this.phase.set("connected");
      this.pickerOpen.set(false);
      await this.persist(target);
      return true;
    } catch (err) {
      this.error.set(err instanceof Error ? err.message : String(err));
      if (this.mode() === "none") {
        this.activeLanHost.set(null);
      }
      return false;
    } finally {
      this.busy.set(false);
    }
  }

  async removeLanHost(url: string): Promise<void> {
    const wasActive = this.mode() === "lan" && this.activeLanHost()?.url === url;
    this.lanHosts.update((list) => list.filter((item) => item.url !== url));
    if (wasActive) {
      this.activeLanHost.set(null);
      await this.store.disconnect();
      this.mode.set("none");
      this.phase.set("picker");
      this.pickerOpen.set(true);
    }
    await this.persist(wasActive ? null : undefined);
  }

  parseLanPairingText(raw: string): { url: string; token: string; name: string } | null {
    const parsed = parsePairingUri(raw);
    if (parsed && parsed.mode === "lan") {
      return { url: parsed.url, token: parsed.token, name: parsed.name };
    }
    return null;
  }

  activeTargetLabel(): string {
    if (this.mode() === "lan" && this.activeLanHost()) {
      return this.activeLanHost()!.name;
    }
    const remote = this.store.activeDevice();
    if (remote) return remote.name;
    return "";
  }
}
