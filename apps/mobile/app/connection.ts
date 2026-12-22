import { Storage, colorScheme, openUrl, platform, setColorScheme, setTheme, signal, type Theme } from "nsh";
import { Haptics } from "nsh/mobile";
import { Fonts } from "nsh-fonts";
import { OAuth2 } from "nsh-oauth2";
import {
  AgentStore,
  BUILTIN_THEMES,
  DEFAULT_THEME_ID,
  NATIVE_OAUTH_CALLBACK_SCHEME,
  SecretVault,
  UiExtensionRegistry,
  appLocale,
  isBorderBeamPreference,
  isEmptySecrets,
  isOrbPreference,
  parseOAuthCallbackUrl,
  relayExchangeOAuthCodeDirect,
  relayOAuthStartUrl,
  serializedTheme,
  setDefaultCriticalAttention,
  setLanguagePreference,
  type BorderBeamPreference,
  type ConnectionSecrets,
  type DaemonTarget,
  type LanguagePreference,
  type OrbPreference,
  type ParsedPairingTarget,
  type RelayAuthProviders,
  type RelayAuthSession,
  type RelayDeviceInfo,
  type ThemeDefinition,
  type TurnFoldMode,
  appendOAuthProviderHint,
  isDaemonDevice,
  parsePairingUri,
  relayFetchDevicesDirect,
  relayFetchProvidersDirect,
  relayLoginDirect,
  relayPollDeviceCodeDirect,
  relayRegisterDirect,
  relayStartDeviceCodeDirect,
  t,
} from "../../../packages/client-core";
import type { ToastNotice } from "./components/ui";

export function formatFriendlyMobileError(err: unknown): string {
  const raw = (err instanceof Error ? err.message : String(err ?? "")).trim();
  if (!raw) return t("mobile.connect.err_unreachable");
  const lower = raw.toLowerCase();
  if (
    lower.includes("os error 10061")
    || lower.includes("connection refused")
    || lower.includes("econnrefused")
    || lower.includes("websocket connection failed")
    || lower.includes("failed to connect")
    || lower.includes("network error")
  ) {
    return t("mobile.connect.err_unreachable");
  }
  if (lower.includes("timed out") || lower.includes("timeout")) {
    return t("mobile.connect.err_timeout");
  }
  if (
    lower.includes("401")
    || lower.includes("unauthorized")
    || lower.includes("invalid username or password")
    || lower.includes("invalid token")
    || lower.includes("missing or invalid")
  ) {
    return t("mobile.connect.err_unauthorized");
  }
  return raw;
}

export interface BrowserRelayPairing {
  relayUrl: string;
  deviceName: string;
  deviceCode: string;
  userCode: string;
  verificationUri: string;
  intervalSecs: number;
}

export interface SavedLanHost {
  id: string;
  name: string;
  url: string;
  token: string;
  addedAtMs: number;
}

export type AppearancePreference = "system" | "light" | "dark";

type PersistedRelayMeta = Omit<RelayAuthSession, "sessionToken">;
type PersistedLanHostMeta = Omit<SavedLanHost, "token">;
type PersistedTargetMeta =
  | { kind: "remote"; relayUrl: string; deviceId: string; deviceName: string }
  | { kind: "lan"; url: string; deviceName: string };

interface PersistedMobileState {
  relay?: PersistedRelayMeta | null;
  lanHosts?: PersistedLanHostMeta[];
  activeTarget?: PersistedTargetMeta | null;
  themeId?: string;
  appearance?: AppearancePreference;
  language?: LanguagePreference;
  haptics?: boolean;
  turnFoldMode?: TurnFoldMode;
  orbStyle?: OrbPreference;
  borderBeam?: BorderBeamPreference;
  uiFont?: string | null;
  monoFont?: string | null;
}

const STORAGE_KEY = "pigcode.mobile.v2";
const SECRETS_KEY = "pigcode.mobile.secrets.v1";

export class MobileAppController {
  readonly store: AgentStore;
  readonly uiExtensions = new UiExtensionRegistry("mobile");
  private readonly vault: SecretVault;
  readonly hydrated = signal(false);
  readonly relaySession = signal<RelayAuthSession | null>(null);
  readonly relayDevices = signal<RelayDeviceInfo[]>([]);
  readonly lanHosts = signal<SavedLanHost[]>([]);
  readonly activeTarget = signal<DaemonTarget | null>(null);
  readonly themeId = signal<string>(DEFAULT_THEME_ID);
  readonly appearance = signal<AppearancePreference>("system");
  readonly language = signal<LanguagePreference>("system");
  readonly hapticsEnabled = signal(true);
  readonly turnFoldMode = signal<TurnFoldMode>("compact");
  readonly orbStyle = signal<OrbPreference>("auto");
  readonly borderBeam = signal<BorderBeamPreference>("off");
  readonly uiFont = signal<string | null>(null);
  readonly monoFont = signal<string | null>(null);
  readonly fontFamilies = signal<string[]>([]);
  readonly busy = signal(false);
  readonly error = signal("");
  readonly toast = signal<ToastNotice | null>(null);
  readonly pendingSharedText = signal<string | null>(null);
  readonly pendingPairing = signal<ParsedPairingTarget | null>(null);
  readonly relayProviders = signal<RelayAuthProviders | null>(null);
  readonly browserPairing = signal<BrowserRelayPairing | null>(null);
  private systemFontsLoaded = false;
  private toastSeq = 0;
  private toastTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(initialStore?: AgentStore) {
    setDefaultCriticalAttention(() => {
      if (this.hapticsEnabled()) {
        Haptics.notification("warning");
      }
    });
    this.store = initialStore ?? new AgentStore(false, false);
    this.vault = new SecretVault({ memoryOnly: Boolean(initialStore) });
  }

  activateUiExtensions(): Promise<unknown> {
    return this.uiExtensions.activate({
      host: "mobile",
      locale: () => appLocale(),
      themeMode: () => {
        const pref = this.appearance();
        if (pref === "light" || pref === "dark") return pref;
        return colorScheme() === "dark" ? "dark" : "light";
      },
      activeThemeId: () => this.themeId(),
      currentSession: () => {
        const id = this.store.current();
        if (!id) return null;
        const meta = this.store.sessions().find((s) => s.id === id);
        return {
          id,
          title: meta?.title ?? "",
          cwd: meta?.cwd ?? this.store.cwd(),
          running: this.store.running()[id] ?? false,
          remoteDeviceId: meta?.remote_device_id ?? this.store.remoteDeviceId() ?? null,
        };
      },
      activeWorkspace: () => this.store.activeWorkspacePath() || this.store.cwd() || null,
      installedPlugins: () =>
        this.store.pluginPackages().map((pkg) => ({
          id: pkg.id,
          name: pkg.name,
          version: pkg.version,
          enabled: pkg.enabled,
        })),
      sessionStats: () => ({
        totals: this.store.sessionTotals(),
        usage: this.store.currentUsage() ?? null,
        breakdown: this.store.currentBreakdown() ?? null,
      }),
      invokeBackend: <T = unknown>(pluginId: string, method: string, params?: unknown) =>
        this.store.invokePluginUi<T>(pluginId, method, params),
      openRightPanelTab: () => {},
      setDraft: (text: string) => this.store.draft.set(text),
      sendMessage: (text: string) => this.store.sendExtensionMessage(text),
      showNotice: (message: string, kind?: "info" | "success" | "error") =>
        this.showToast(message, kind ?? "info"),
    });
  }

  hapticSelect(): void {
    if (this.hapticsEnabled()) Haptics.selection();
  }

  queueSharedText(text: string, subject?: string): void {
    const body = text.trim();
    const subj = subject?.trim() ?? "";
    const formatted = subj && body && !body.includes(subj)
      ? `${subj}\n\n${body}`
      : (body || subj);
    if (!formatted) return;
    this.pendingSharedText.update((prev) => (prev ? `${prev}\n\n${formatted}` : formatted));
    this.showToast(t("mobile.chat.shared_text_received"), "info");
  }

  consumeSharedText(): string | null {
    const pending = this.pendingSharedText();
    if (!pending) return null;
    this.pendingSharedText.set(null);
    return pending;
  }

  hapticImpact(style: "light" | "medium" | "heavy" = "light"): void {
    if (this.hapticsEnabled()) Haptics.impact(style);
  }

  hapticNotify(kind: "success" | "warning" | "error" = "success"): void {
    if (this.hapticsEnabled()) Haptics.notification(kind);
  }

  showToast(message: string, kind: "error" | "success" | "info" = "info", durationMs = 3500): void {
    const text = message.trim();
    if (!text) return;
    if (this.toastTimer) {
      clearTimeout(this.toastTimer);
      this.toastTimer = null;
    }
    const id = ++this.toastSeq;
    this.toast.set({ id, kind, message: text });
    if (kind === "error") {
      this.error.set(text);
    }
    this.toastTimer = setTimeout(() => {
      if (this.toast()?.id === id) {
        this.toast.set(null);
        this.error.set("");
      }
      this.toastTimer = null;
    }, durationMs);
  }

  reportError(err: unknown): void {
    const friendly = formatFriendlyMobileError(err);
    this.showToast(friendly, "error", 4000);
  }

  dismissToast(): void {
    if (this.toastTimer) {
      clearTimeout(this.toastTimer);
      this.toastTimer = null;
    }
    this.toast.set(null);
    this.error.set("");
  }

  async hydrate(): Promise<void> {
    this.loadSystemFonts();
    try {
      const [raw, storedSecrets] = await Promise.all([
        Storage.getItem(STORAGE_KEY),
        this.vault.readJson<ConnectionSecrets>(SECRETS_KEY),
      ]);
      if (raw) {
        const parsed = JSON.parse(raw) as PersistedMobileState;
        const secrets = storedSecrets ?? {};

        if (parsed.relay && secrets.relaySessionToken) {
          this.relaySession.set({
            ...parsed.relay,
            sessionToken: secrets.relaySessionToken,
          });
        }

        if (Array.isArray(parsed.lanHosts)) {
          const hydratedHosts: SavedLanHost[] = [];
          for (const host of parsed.lanHosts) {
            const token = secrets.lanTokens?.[host.url];
            if (token) hydratedHosts.push({ ...host, token });
          }
          this.lanHosts.set(hydratedHosts);
        }

        if (typeof parsed.uiFont === "string") this.uiFont.set(parsed.uiFont.trim() || null);
        if (typeof parsed.monoFont === "string") this.monoFont.set(parsed.monoFont.trim() || null);
        if (parsed.themeId) this.applyTheme(parsed.themeId, false);
        else if (this.uiFont() || this.monoFont()) this.syncActiveTheme();
        if (parsed.appearance) {
          const activeMode = this.activeTheme().mode;
          this.applyAppearance(activeMode ?? parsed.appearance, false);
        }
        if (parsed.language) this.applyLanguage(parsed.language, false);
        if (typeof parsed.haptics === "boolean") this.hapticsEnabled.set(parsed.haptics);
        if (parsed.turnFoldMode === "compact" || parsed.turnFoldMode === "timeline") {
          this.turnFoldMode.set(parsed.turnFoldMode);
        }
        if (isOrbPreference(parsed.orbStyle)) {
          this.orbStyle.set(parsed.orbStyle);
        }
        if (isBorderBeamPreference(parsed.borderBeam)) {
          this.borderBeam.set(parsed.borderBeam);
        }

        const savedTarget = parsed.activeTarget;
        if (savedTarget) {
          let target: DaemonTarget | null = null;
          if (savedTarget.kind === "remote") {
            const sessionToken = this.relaySession()?.sessionToken;
            if (sessionToken) target = { ...savedTarget, sessionToken };
          } else if (savedTarget.kind === "lan") {
            const token = secrets.lanTokens?.[savedTarget.url];
            if (token) target = { ...savedTarget, token };
          }
          if (target) {
            this.activeTarget.set(target);
            void this.store.connectTarget(target).catch((err) => {
              this.reportError(err);
            });
          }
        }

        if (this.relaySession()) {
          void this.refreshRelayDevices();
        }
      }
    } catch {
      // Ignore corrupt storage and start fresh.
    } finally {
      this.hydrated.set(true);
    }
  }

  private async persist(): Promise<void> {
    const relay = this.relaySession();
    const hosts = this.lanHosts();
    const active = this.activeTarget();

    const lanTokens: Record<string, string> = {};
    for (const host of hosts) {
      if (host.token) lanTokens[host.url] = host.token;
    }
    if (active?.kind === "lan" && active.token) {
      lanTokens[active.url] = active.token;
    }

    const secrets: ConnectionSecrets = {
      ...(relay?.sessionToken ? { relaySessionToken: relay.sessionToken } : {}),
      ...(Object.keys(lanTokens).length > 0 ? { lanTokens } : {}),
    };

    const relayMeta: PersistedRelayMeta | null = relay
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
    const lanHostsMeta: PersistedLanHostMeta[] = hosts.map(({ token: _token, ...meta }) => meta);
    const activeTargetMeta: PersistedTargetMeta | null = !active || active.kind === "local"
      ? null
      : active.kind === "remote"
        ? {
            kind: "remote",
            relayUrl: active.relayUrl,
            deviceId: active.deviceId,
            deviceName: active.deviceName,
          }
        : {
            kind: "lan",
            url: active.url,
            deviceName: active.deviceName,
          };

    const payload: PersistedMobileState = {
      relay: relayMeta,
      lanHosts: lanHostsMeta,
      activeTarget: activeTargetMeta,
      themeId: this.themeId(),
      appearance: this.appearance(),
      language: this.language(),
      haptics: this.hapticsEnabled(),
      turnFoldMode: this.turnFoldMode(),
      orbStyle: this.orbStyle(),
      borderBeam: this.borderBeam(),
      uiFont: this.uiFont(),
      monoFont: this.monoFont(),
    };
    try {
      await Promise.all([
        this.vault.writeJson(SECRETS_KEY, isEmptySecrets(secrets) ? null : secrets),
        Storage.setItem(STORAGE_KEY, JSON.stringify(payload)),
      ]);
    } catch {
      // Ignore quota / unavailable storage errors in tests.
    }
  }

  activeTheme(): ThemeDefinition {
    return (
      BUILTIN_THEMES.find((item) => item.id === this.themeId()) ??
      BUILTIN_THEMES[0]
    );
  }

  private syncActiveTheme(): void {
    const theme = this.activeTheme();
    try {
      setTheme(
        JSON.parse(
          serializedTheme(theme, [], { ui: this.uiFont(), mono: this.monoFont() }),
        ) as Theme,
      );
    } catch {
      // Ignore theme application errors in restricted test hosts.
    }
  }

  loadSystemFonts(): void {
    if (this.systemFontsLoaded) return;
    this.systemFontsLoaded = true;
    try {
      this.fontFamilies.set(Fonts.available() ? Fonts.families() : []);
    } catch {
      this.fontFamilies.set([]);
    }
  }

  applyTheme(themeId: string, save = true): void {
    const theme = BUILTIN_THEMES.find((item) => item.id === themeId) ?? BUILTIN_THEMES[0];
    this.themeId.set(theme.id);
    if (theme.mode) {
      this.appearance.set(theme.mode);
      setColorScheme(theme.mode);
    }
    this.syncActiveTheme();
    if (save) void this.persist();
  }

  setFonts(ui: string | null, mono: string | null): void {
    this.uiFont.set(ui?.trim() || null);
    this.monoFont.set(mono?.trim() || null);
    this.syncActiveTheme();
    void this.persist();
  }

  applyAppearance(mode: AppearancePreference, save = true): void {
    this.appearance.set(mode);
    setColorScheme(mode);
    if (save) void this.persist();
  }

  applyLanguage(lang: LanguagePreference, save = true): void {
    this.language.set(lang);
    setLanguagePreference(lang);
    if (save) void this.persist();
  }

  setHapticsEnabled(enabled: boolean): void {
    this.hapticsEnabled.set(enabled);
    if (enabled) Haptics.selection();
    void this.persist();
  }

  setTurnFoldMode(mode: TurnFoldMode): void {
    this.turnFoldMode.set(mode);
    void this.persist();
  }

  setOrbStyle(style: OrbPreference): void {
    this.orbStyle.set(style);
    void this.persist();
  }

  setBorderBeam(beam: BorderBeamPreference): void {
    this.borderBeam.set(beam);
    void this.persist();
  }

  async fetchRelayProviders(relayUrl: string): Promise<RelayAuthProviders | null> {
    try {
      const info = await relayFetchProvidersDirect(relayUrl);
      this.relayProviders.set(info);
      return info;
    } catch {
      this.relayProviders.set(null);
      return null;
    }
  }

  async startRelayBrowserSignIn(
    relayUrl: string,
    deviceName: string,
    provider?: "google" | "github",
  ): Promise<BrowserRelayPairing | null> {
    this.busy.set(true);
    this.error.set("");
    try {
      const osName = platform.os === "ios" ? "ios" : platform.os === "android" ? "android" : "mobile";
      const challenge = await relayStartDeviceCodeDirect(relayUrl, deviceName, osName);
      const verificationUri = appendOAuthProviderHint(challenge.verification_uri, provider);
      const active: BrowserRelayPairing = {
        relayUrl,
        deviceName,
        deviceCode: challenge.device_code,
        userCode: challenge.user_code,
        verificationUri,
        intervalSecs: Math.max(2, challenge.interval_secs || 2),
      };
      this.browserPairing.set(active);
      void openUrl(verificationUri).catch(() => {});
      return active;
    } catch (err) {
      this.reportError(err);
      this.hapticNotify("error");
      return null;
    } finally {
      this.busy.set(false);
    }
  }

  async signInRelayOAuth(
    relayUrl: string,
    provider: "google" | "github",
    deviceName: string,
  ): Promise<boolean> {
    this.busy.set(true);
    this.error.set("");
    this.browserPairing.set(null);
    try {
      const startUrl = relayOAuthStartUrl(relayUrl, provider);
      const callbackUrl = await OAuth2.openAuthSession({
        url: startUrl,
        callbackScheme: NATIVE_OAUTH_CALLBACK_SCHEME,
      });
      if (!callbackUrl) return false;
      const parsed = parseOAuthCallbackUrl(callbackUrl);
      if (parsed.error) {
        this.reportError(new Error(parsed.error));
        this.hapticNotify("error");
        return false;
      }
      if (!parsed.code) {
        this.reportError(new Error("Missing OAuth authorization code"));
        this.hapticNotify("error");
        return false;
      }
      const session = await relayExchangeOAuthCodeDirect(relayUrl, parsed.code, deviceName);
      this.relaySession.set(session);
      await this.persist();
      await this.refreshRelayDevices();
      const online = this.relayDevices().find((d) => d.online && d.device_id !== session.deviceId);
      if (online) {
        await this.connectRelayDevice(online);
      }
      this.hapticNotify("success");
      return true;
    } catch (err) {
      const code = (err as { code?: string } | null)?.code;
      if (code === "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM") {
        await this.startRelayBrowserSignIn(relayUrl, deviceName, provider);
        return false;
      }
      this.reportError(err);
      this.hapticNotify("error");
      return false;
    } finally {
      this.busy.set(false);
    }
  }

  cancelRelayBrowserSignIn(): void {
    this.browserPairing.set(null);
    void OAuth2.closeAuthSession().catch(() => {});
  }

  async pollRelayBrowserSignInOnce(): Promise<"pending" | "expired" | "approved" | "idle"> {
    const active = this.browserPairing();
    if (!active) return "idle";
    try {
      const res = await relayPollDeviceCodeDirect(
        active.relayUrl,
        active.deviceCode,
        active.deviceName,
      );
      if (res.status === "approved") {
        this.browserPairing.set(null);
        this.relaySession.set(res.session);
        await this.persist();
        await this.refreshRelayDevices();
        const online = this.relayDevices().find((d) => d.online && d.device_id !== res.session.deviceId);
        if (online) {
          await this.connectRelayDevice(online);
        }
        this.hapticNotify("success");
        return "approved";
      }
      if (res.status === "expired") {
        this.browserPairing.set(null);
        return "expired";
      }
      return "pending";
    } catch {
      return "pending";
    }
  }

  async signInRelay(
    mode: "login" | "register",
    relayUrl: string,
    username: string,
    password: string,
    deviceName: string,
  ): Promise<boolean> {
    this.busy.set(true);
    this.error.set("");
    try {
      const osName = platform.os === "ios" ? "ios" : platform.os === "android" ? "android" : "mobile";
      const session = mode === "register"
        ? await relayRegisterDirect({ relayUrl, username, password, deviceName, os: osName })
        : await relayLoginDirect({ relayUrl, username, password, deviceName, os: osName });
      this.relaySession.set(session);
      await this.persist();
      await this.refreshRelayDevices();
      const online = this.relayDevices().find((d) => d.online && d.device_id !== session.deviceId);
      if (online) {
        await this.connectRelayDevice(online);
      }
      this.hapticNotify("success");
      return true;
    } catch (err) {
      this.reportError(err);
      this.hapticNotify("error");
      return false;
    } finally {
      this.busy.set(false);
    }
  }

  async refreshRelayDevices(): Promise<void> {
    const session = this.relaySession();
    if (!session) return;
    try {
      const devices = await relayFetchDevicesDirect(session.relayUrl, session.sessionToken);
      // Only list controllable daemon hosts (exclude pure client entries).
      this.relayDevices.set(
        devices.filter((d) => d.device_id !== session.deviceId && isDaemonDevice(d)),
      );
    } catch (err) {
      this.reportError(err);
    }
  }

  async connectRelayDevice(device: RelayDeviceInfo): Promise<void> {
    const session = this.relaySession();
    if (!session) return;
    this.busy.set(true);
    this.error.set("");
    const target: DaemonTarget = {
      kind: "remote",
      relayUrl: session.relayUrl,
      sessionToken: session.sessionToken,
      deviceId: device.device_id,
      deviceName: device.name,
    };
    try {
      this.activeTarget.set(target);
      await this.persist();
      await this.store.connectTarget(target);
      this.dismissToast();
      this.showToast(t("mobile.connect.connected_toast", { name: device.name }), "success", 2200);
      this.hapticNotify("success");
    } catch (err) {
      this.reportError(err);
      this.hapticNotify("error");
    } finally {
      this.busy.set(false);
    }
  }

  async connectLanHost(params: { url: string; token: string; name?: string }): Promise<boolean> {
    const url = params.url.trim();
    const token = params.token.trim();
    if (!url || !token) return false;
    const name = params.name?.trim() || url.replace(/^wss?:\/\//i, "").replace(/\/.*$/, "");
    const host: SavedLanHost = {
      id: `lan-${url}`,
      name,
      url,
      token,
      addedAtMs: Date.now(),
    };
    this.lanHosts.update((list) => [host, ...list.filter((item) => item.url !== url)]);
    const target: DaemonTarget = {
      kind: "lan",
      url,
      token,
      deviceName: name,
    };
    this.busy.set(true);
    this.error.set("");
    try {
      this.activeTarget.set(target);
      await this.persist();
      await this.store.connectTarget(target);
      this.dismissToast();
      this.showToast(t("mobile.connect.connected_toast", { name }), "success", 2200);
      this.hapticNotify("success");
      return true;
    } catch (err) {
      this.reportError(err);
      this.hapticNotify("error");
      return false;
    } finally {
      this.busy.set(false);
    }
  }

  removeLanHost(id: string): void {
    const removed = this.lanHosts().find((item) => item.id === id);
    this.lanHosts.update((list) => list.filter((item) => item.id !== id));
    const active = this.activeTarget();
    if (removed && active?.kind === "lan" && active.url === removed.url) {
      void this.disconnect();
    }
    void this.persist();
  }

  async disconnect(): Promise<void> {
    this.activeTarget.set(null);
    await this.store.disconnect();
    await this.persist();
  }

  async signOutRelay(): Promise<void> {
    const active = this.activeTarget();
    this.relaySession.set(null);
    this.relayDevices.set([]);
    if (active?.kind === "remote") {
      this.activeTarget.set(null);
      await this.store.disconnect();
    }
    await this.persist();
  }

  handleIncomingUrl(rawUrl: string): boolean {
    const parsed = parsePairingUri(rawUrl);
    if (!parsed) return false;
    this.pendingPairing.set(parsed);
    return true;
  }

  async confirmPendingPairing(): Promise<void> {
    const pending = this.pendingPairing();
    this.pendingPairing.set(null);
    if (!pending) return;
    if (pending.mode === "lan") {
      await this.connectLanHost({ url: pending.url, token: pending.token, name: pending.name });
    }
  }

  activeDeviceLabel(): string {
    const target = this.activeTarget();
    if (!target) return "";
    if (target.kind === "remote" || target.kind === "lan") return target.deviceName;
    return "Local";
  }

  inboxCount(): number {
    const approvals = Object.values(this.store.approvals()).reduce((sum, list) => sum + list.length, 0);
    const questions = Object.values(this.store.questions()).filter(
      (item) => item !== null && !item.awaitingDispatcher,
    ).length;
    return approvals + questions;
  }
}
