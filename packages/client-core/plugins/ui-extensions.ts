import { Storage, computed, signal } from "nsh";
import { Extensions, type ExtensionActivation, type ExtensionInfo } from "nsh/extensions";
import {
  checkForExtension,
  downloadExtension,
  installedExtensions,
  type UpdateProgress,
} from "nsh/updater";
import {
  PIG_UI_EXTENSION_API_VERSION,
  type Disposer,
  type PigUiApi,
  type PigUiExtensionActivate,
  type PigUiExtensionHost,
  type UiBackgroundContribution,
  type UiExtensionActiveProvider,
  type UiExtensionInstalledPlugin,
  type UiExtensionSessionSnapshot,
  type UiHeroContribution,
  type UiRightPanelTabContribution,
  type UiSessionStatsSnapshot,
  type UiSettingsSectionContribution,
  type UiSidebarSectionContribution,
  type UiSkinContribution,
  type UiStatusWidgetContribution,
  type UiTitleBarWidgetContribution,
  type UiToolRendererContribution,
  type UiTurnFooterWidgetContribution,
} from "../../../sdk/pig-ui-plugin/index";

const DISABLED_STORAGE_KEY = "pig.ui_extensions.disabled.v1";
const META_STORAGE_KEY = "pig.ui_extensions.meta.v1";

export type UiExtensionState = ExtensionInfo["state"] | "dev";

export interface UiExtensionCatalogMeta {
  readonly name?: string;
  readonly description?: Record<string, string>;
  readonly feedUrl?: string | null;
  readonly api?: string;
}

export interface UiInstalledExtension {
  readonly id: string;
  readonly version: string;
  readonly build: number;
  readonly api: string;
  readonly state: UiExtensionState;
  readonly enabled: boolean;
  readonly source: "nsh" | "dev";
  readonly name?: string;
  readonly description?: Record<string, string>;
  readonly feedUrl?: string | null;
  readonly error?: string;
}

export interface RegisteredRightPanelTab extends UiRightPanelTabContribution {
  readonly extensionId: string;
}

export interface RegisteredToolRenderer extends UiToolRendererContribution {
  readonly extensionId: string;
}

export interface RegisteredSidebarSection extends UiSidebarSectionContribution {
  readonly extensionId: string;
}

export interface RegisteredStatusWidget extends UiStatusWidgetContribution {
  readonly extensionId: string;
}

export interface RegisteredTurnFooterWidget extends UiTurnFooterWidgetContribution {
  readonly extensionId: string;
}

export interface RegisteredSettingsSection extends UiSettingsSectionContribution {
  readonly extensionId: string;
}

export interface RegisteredBackground extends UiBackgroundContribution {
  readonly extensionId: string;
}

export interface RegisteredHero extends UiHeroContribution {
  readonly extensionId: string;
}

export interface RegisteredTitleBarWidget extends UiTitleBarWidgetContribution {
  readonly extensionId: string;
}

export interface RegisteredSkin extends UiSkinContribution {
  readonly extensionId: string;
  readonly themeId: string;
}

export function skinThemeId(extensionId: string, skinId: string): string {
  return `skin:${extensionId}:${skinId}`;
}

export interface UiExtensionHostBindings {
  readonly host: PigUiExtensionHost;
  readonly locale: () => string;
  readonly themeMode: () => "light" | "dark";
  readonly activeThemeId: () => string;
  readonly currentSession: () => UiExtensionSessionSnapshot | null;
  readonly activeWorkspace: () => string | null;
  readonly installedPlugins: () => readonly UiExtensionInstalledPlugin[];
  readonly activeProvider?: () => UiExtensionActiveProvider | null;
  readonly sessionStats: () => UiSessionStatsSnapshot;
  readonly invokeBackend: <T = unknown>(
    pluginId: string,
    method: string,
    params?: unknown,
  ) => Promise<T>;
  readonly openRightPanelTab: (tabId: string) => void;
  readonly setDraft: (text: string) => void;
  readonly sendMessage?: (text: string) => boolean;
  readonly showNotice: (message: string, kind?: "info" | "success" | "error") => void;
}

export interface UiExtensionInstallResult {
  readonly status: "installed" | "downloaded" | "up_to_date" | "unavailable";
  readonly version?: string;
  readonly build?: number;
}

export interface UiExtensionUninstallResult {
  readonly removed: boolean;
  readonly restartRecommended: boolean;
}

function formatExtensionError(error: unknown): string {
  if (error instanceof Error && error.message) return error.message;
  if (typeof error === "string" && error.trim()) return error;
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}

function sortByOrder<T extends { id: string; order?: number }>(items: readonly T[]): T[] {
  return [...items].sort((a, b) => (a.order ?? 0) - (b.order ?? 0) || a.id.localeCompare(b.id));
}

function matchesTool(tools: string | readonly string[], toolName: string): boolean {
  if (typeof tools === "string") return tools === "*" || tools === toolName;
  return tools.includes(toolName) || tools.includes("*");
}

/**
 * Resolves the owning extension id for a registration call.
 * NSH executes every loaded `.nshpkg` extension inside a module named
 * `ext/<id>.js`, so inspecting the call stack attributes contributions to the
 * exact extension even when `Extensions.activate(sharedApi)` shares one API.
 */
function inferCallerExtensionId(fallback: string): string {
  if (fallback !== "nsh.extension") return fallback;
  try {
    const stack = new Error().stack ?? "";
    const match = /ext\/([A-Za-z0-9._-]+)\.js/.exec(stack);
    if (match?.[1]) return match[1];
  } catch {
    // Ignore stack inspection errors on runtimes without Error.stack.
  }
  return fallback;
}

/**
 * Reactive client-side registry and host runtime for NSH UI extensions (`.nshpkg`)
 * as well as dev/test local extensions.
 */
export class UiExtensionRegistry {
  readonly host: PigUiExtensionHost;
  readonly installed = signal<UiInstalledExtension[]>([]);
  readonly disabledIds = signal<Record<string, boolean>>({});
  readonly uninstalledIds = signal<Record<string, boolean>>({});
  readonly catalogMeta = signal<Record<string, UiExtensionCatalogMeta>>({});
  readonly activeBackgroundId = signal<string | null>(null);
  readonly activeHeroId = signal<string | null>(null);
  readonly pendingRestart = signal<Record<string, boolean>>({});
  readonly downloading = signal<Record<string, UpdateProgress>>({});
  readonly lastError = signal("");

  private readonly rawRightPanelTabs = signal<RegisteredRightPanelTab[]>([]);
  private readonly rawToolRenderers = signal<RegisteredToolRenderer[]>([]);
  private readonly rawSidebarSections = signal<RegisteredSidebarSection[]>([]);
  private readonly rawStatusWidgets = signal<RegisteredStatusWidget[]>([]);
  private readonly rawTurnFooterWidgets = signal<RegisteredTurnFooterWidget[]>([]);
  private readonly rawSettingsSections = signal<RegisteredSettingsSection[]>([]);
  private readonly rawTitleBarWidgets = signal<RegisteredTitleBarWidget[]>([]);
  private readonly rawBackgrounds = signal<RegisteredBackground[]>([]);
  private readonly rawHeroes = signal<RegisteredHero[]>([]);
  private readonly rawSkins = signal<RegisteredSkin[]>([]);

  readonly rightPanelTabs = computed(() =>
    this.rawRightPanelTabs().filter((item) => this.isOwnerActive(item.extensionId)),
  );
  readonly toolRenderers = computed(() =>
    this.rawToolRenderers().filter((item) => this.isOwnerActive(item.extensionId)),
  );
  readonly sidebarSections = computed(() =>
    this.rawSidebarSections().filter((item) => this.isOwnerActive(item.extensionId)),
  );
  readonly statusWidgets = computed(() =>
    this.rawStatusWidgets().filter((item) => this.isOwnerActive(item.extensionId)),
  );
  readonly turnFooterWidgets = computed(() =>
    this.rawTurnFooterWidgets().filter((item) => this.isOwnerActive(item.extensionId)),
  );
  readonly settingsSections = computed(() =>
    this.rawSettingsSections().filter((item) => this.isOwnerActive(item.extensionId)),
  );
  readonly titleBarWidgets = computed(() =>
    this.rawTitleBarWidgets().filter((item) => this.isOwnerActive(item.extensionId)),
  );
  readonly backgrounds = computed(() =>
    this.rawBackgrounds().filter((item) => this.isOwnerActive(item.extensionId)),
  );
  readonly heroes = computed(() =>
    this.rawHeroes().filter((item) => this.isOwnerActive(item.extensionId)),
  );
  readonly skins = computed(() =>
    this.rawSkins().filter((item) => this.isOwnerActive(item.extensionId)),
  );

  private bindings: UiExtensionHostBindings | null = null;
  private activated = false;
  private persistedLoaded = false;
  private readonly disposersByExtension = new Map<string, Disposer[]>();
  private readonly devExtensions = new Map<string, UiInstalledExtension>();
  private readonly nshErrors = new Map<string, string>();
  private sharedApi: PigUiApi | null = null;

  constructor(host: PigUiExtensionHost) {
    this.host = host;
  }

  private isOwnerActive(extensionId: string): boolean {
    return !this.disabledIds()[extensionId] && !this.uninstalledIds()[extensionId];
  }

  private async loadPersistedState(): Promise<void> {
    if (this.persistedLoaded) return;
    this.persistedLoaded = true;
    try {
      const rawDisabled = await Storage.getItem(DISABLED_STORAGE_KEY);
      if (rawDisabled) {
        const parsed = JSON.parse(rawDisabled) as unknown;
        if (Array.isArray(parsed)) {
          const map: Record<string, boolean> = {};
          for (const item of parsed) {
            if (typeof item === "string" && item.trim()) map[item.trim()] = true;
          }
          this.disabledIds.set(map);
        }
      }
    } catch {
      // Ignore storage read errors in headless/restricted environments.
    }
    try {
      const rawMeta = await Storage.getItem(META_STORAGE_KEY);
      if (rawMeta) {
        const parsed = JSON.parse(rawMeta) as unknown;
        if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
          this.catalogMeta.set(parsed as Record<string, UiExtensionCatalogMeta>);
        }
      }
    } catch {
      // Ignore storage read errors.
    }
  }

  private persistDisabledIds(map: Record<string, boolean>): void {
    const ids = Object.keys(map).filter((key) => map[key]).sort();
    void Storage.setItem(DISABLED_STORAGE_KEY, JSON.stringify(ids)).catch(() => {});
  }

  private persistCatalogMeta(meta: Record<string, UiExtensionCatalogMeta>): void {
    void Storage.setItem(META_STORAGE_KEY, JSON.stringify(meta)).catch(() => {});
  }

  /** Attaches host bindings and activates all launcher-loaded NSH extensions once. */
  async activate(bindings: UiExtensionHostBindings): Promise<ExtensionActivation[]> {
    this.bindings = bindings;
    this.sharedApi = this.createScopedApi("nsh.extension");
    await this.loadPersistedState();
    this.refreshInstalledList();
    if (this.activated) return [];
    this.activated = true;
    try {
      const results = await Extensions.activate(this.sharedApi);
      for (const result of results) {
        if (!result.ok) {
          this.nshErrors.set(result.id, formatExtensionError(result.error));
        }
      }
      this.refreshInstalledList();
      return results;
    } catch (error) {
      this.lastError.set(formatExtensionError(error));
      this.refreshInstalledList();
      return [];
    }
  }

  /** Stores friendly marketplace metadata so standalone UI extensions show names & descriptions. */
  rememberCatalogMetadata(entries: Readonly<Record<string, UiExtensionCatalogMeta>>): void {
    const current = this.catalogMeta();
    let changed = false;
    const next: Record<string, UiExtensionCatalogMeta> = { ...current };
    for (const [id, meta] of Object.entries(entries)) {
      const prev = current[id];
      const merged: UiExtensionCatalogMeta = {
        name: meta.name ?? prev?.name,
        description: meta.description ?? prev?.description,
        feedUrl: meta.feedUrl !== undefined ? meta.feedUrl : prev?.feedUrl,
        api: meta.api ?? prev?.api,
      };
      if (JSON.stringify(prev) !== JSON.stringify(merged)) {
        next[id] = merged;
        changed = true;
      }
    }
    if (changed) {
      this.catalogMeta.set(next);
      this.persistCatalogMeta(next);
      this.refreshInstalledList();
    }
  }

  /** Returns whether a UI extension is currently enabled. */
  isExtensionEnabled(id: string): boolean {
    return !this.disabledIds()[id];
  }

  /** Enables or disables a UI extension immediately and persists the choice. */
  setExtensionEnabled(id: string, enabled: boolean): void {
    const next = { ...this.disabledIds() };
    if (enabled) {
      delete next[id];
    } else {
      next[id] = true;
    }
    this.disabledIds.set(next);
    this.persistDisabledIds(next);
    if (!enabled) {
      this.clearActiveVisualsOwnedBy(id);
    }
    this.refreshInstalledList();
  }

  toggleExtensionEnabled(id: string): boolean {
    const next = !this.isExtensionEnabled(id);
    this.setExtensionEnabled(id, next);
    return next;
  }

  /**
   * Uninstalls a UI extension via NSH's native `Extensions.uninstall()`
   * (running cleanup and removing installed files without requiring a restart).
   */
  async uninstallExtension(id: string): Promise<UiExtensionUninstallResult> {
    this.lastError.set("");
    const existing = this.installed().find((ext) => ext.id === id);
    const isNsh = existing?.source === "nsh";
    let removed = false;
    let hotUninstalled = false;
    if (this.devExtensions.has(id)) {
      this.disposeExtension(id);
      this.devExtensions.delete(id);
      removed = true;
    }
    if (isNsh || !removed) {
      if (typeof Extensions.uninstall === "function") {
        try {
          await Extensions.uninstall(id);
          this.disposeExtension(id);
          removed = true;
          hotUninstalled = true;
        } catch (error) {
          const message = formatExtensionError(error);
          this.lastError.set(message);
          throw new Error(message);
        }
      }
    }
    this.uninstalledIds.update((all) => ({ ...all, [id]: true }));
    if (this.disabledIds()[id]) {
      const nextDisabled = { ...this.disabledIds() };
      delete nextDisabled[id];
      this.disabledIds.set(nextDisabled);
      this.persistDisabledIds(nextDisabled);
    }
    if (this.pendingRestart()[id]) {
      const nextPending = { ...this.pendingRestart() };
      delete nextPending[id];
      this.pendingRestart.set(nextPending);
    }
    this.clearActiveVisualsOwnedBy(id);
    this.refreshInstalledList();
    return {
      removed: removed || Boolean(existing),
      restartRecommended: Boolean(isNsh) && !hotUninstalled,
    };
  }

  private clearActiveVisualsOwnedBy(extensionId: string): void {
    const activeBg = this.activeBackgroundId();
    if (activeBg && this.rawBackgrounds().some((bg) => bg.id === activeBg && bg.extensionId === extensionId)) {
      this.activeBackgroundId.set(null);
    }
    const activeHero = this.activeHeroId();
    if (activeHero && this.rawHeroes().some((hero) => hero.id === activeHero && hero.extensionId === extensionId)) {
      this.activeHeroId.set(null);
    }
  }

  /**
   * Registers and activates an in-process UI extension (used for local development
   * under `nsh run` and end-to-end automated tests in `nsh test`).
   */
  async registerLocalExtension(
    id: string,
    activateFn: PigUiExtensionActivate,
    meta?: { version?: string; build?: number; api?: string; name?: string; description?: Record<string, string> },
  ): Promise<{ ok: boolean; error?: string }> {
    const extensionId = id.trim();
    if (!extensionId) {
      return { ok: false, error: "Extension id must not be empty" };
    }
    this.unregisterLocalExtension(extensionId);
    if (this.uninstalledIds()[extensionId]) {
      const nextUninstalled = { ...this.uninstalledIds() };
      delete nextUninstalled[extensionId];
      this.uninstalledIds.set(nextUninstalled);
    }
    const disposers: Disposer[] = [];
    this.disposersByExtension.set(extensionId, disposers);
    const api = this.createScopedApi(extensionId, disposers);
    const baseInfo: UiInstalledExtension = {
      id: extensionId,
      version: meta?.version ?? "0.0.0-dev",
      build: meta?.build ?? 1,
      api: meta?.api ?? PIG_UI_EXTENSION_API_VERSION,
      state: "dev",
      enabled: this.isExtensionEnabled(extensionId),
      source: "dev",
      name: meta?.name,
      description: meta?.description,
    };
    try {
      const teardown = await activateFn(api);
      if (typeof teardown === "function") disposers.push(teardown);
      this.devExtensions.set(extensionId, baseInfo);
      this.refreshInstalledList();
      return { ok: true };
    } catch (error) {
      const message = formatExtensionError(error);
      this.disposeExtension(extensionId);
      this.devExtensions.set(extensionId, {
        ...baseInfo,
        state: "failed",
        error: message,
      });
      this.refreshInstalledList();
      return { ok: false, error: message };
    }
  }

  /** Unregisters a dev/test extension and runs all of its disposers cleanly. */
  unregisterLocalExtension(id: string): void {
    this.disposeExtension(id);
    this.devExtensions.delete(id);
    this.refreshInstalledList();
  }

  /** Returns the scoped `PigUiApi` used to pass into slot render callbacks. */
  apiFor(extensionId: string): PigUiApi {
    if (!this.sharedApi) {
      this.sharedApi = this.createScopedApi(extensionId);
    }
    return this.sharedApi;
  }

  /** Finds the highest-priority registered tool renderer matching `toolName`. */
  findToolRenderer(toolName: string): RegisteredToolRenderer | null {
    const candidates = this.toolRenderers().filter((item) => matchesTool(item.tools, toolName));
    if (candidates.length === 0) return null;
    candidates.sort(
      (a, b) => (b.priority ?? 0) - (a.priority ?? 0) || a.id.localeCompare(b.id),
    );
    return candidates[0] ?? null;
  }

  findRightPanelTab(tabId: string): RegisteredRightPanelTab | null {
    return this.rightPanelTabs().find((tab) => tab.id === tabId) ?? null;
  }

  activeBackground(): RegisteredBackground | null {
    const id = this.activeBackgroundId();
    if (!id) return null;
    return this.backgrounds().find((bg) => bg.id === id) ?? null;
  }

  activeHero(): RegisteredHero | null {
    const id = this.activeHeroId();
    if (!id) return null;
    return this.heroes().find((hero) => hero.id === id) ?? null;
  }

  activeSkinForTheme(themeId: string): RegisteredSkin | null {
    if (!themeId) return null;
    return this.skins().find((skin) => skin.themeId === themeId) ?? null;
  }

  settingsSectionsFor(target: "appearance" | "plugins"): RegisteredSettingsSection[] {
    return this.settingsSections().filter((section) => section.target === target);
  }

  setActiveBackground(id: string | null): void {
    if (id === null) {
      this.activeBackgroundId.set(null);
      return;
    }
    if (this.backgrounds().some((bg) => bg.id === id)) {
      this.activeBackgroundId.set(id);
    }
  }

  setActiveHero(id: string | null): void {
    if (id === null) {
      this.activeHeroId.set(null);
      return;
    }
    if (this.heroes().some((hero) => hero.id === id)) {
      this.activeHeroId.set(id);
    }
  }

  /** Refreshes the list of installed NSH + dev extensions. */
  refreshInstalledList(): void {
    const list: UiInstalledExtension[] = [];
    const seen = new Set<string>();
    const uninstalled = this.uninstalledIds();
    const disabled = this.disabledIds();
    const metaMap = this.catalogMeta();

    try {
      let sourceList: readonly Pick<ExtensionInfo, "id" | "version" | "build" | "api" | "state">[] = [];
      if (typeof Extensions.list === "function") {
        // `Extensions.list()` is the live runtime registry updated by `Extensions.install()`
        // and `Extensions.uninstall()`. Never fall back to `installedExtensions()` just
        // because `Extensions.list()` is empty — `installedExtensions()` is a boot-time
        // snapshot and would resurrect the last uninstalled extension.
        sourceList = Extensions.list();
      } else {
        sourceList = installedExtensions();
      }
      for (const ext of sourceList) {
        if (uninstalled[ext.id]) continue;
        seen.add(ext.id);
        const meta = metaMap[ext.id];
        list.push({
          id: ext.id,
          version: ext.version,
          build: ext.build,
          api: ext.api,
          state: ext.state,
          enabled: !disabled[ext.id],
          source: "nsh",
          name: meta?.name,
          description: meta?.description,
          feedUrl: meta?.feedUrl,
          error: this.nshErrors.get(ext.id),
        });
      }
    } catch {
      // Dev runs or platforms without NSH launcher extension metadata.
    }
    for (const dev of this.devExtensions.values()) {
      if (!seen.has(dev.id) && !uninstalled[dev.id]) {
        const meta = metaMap[dev.id];
        list.push({
          ...dev,
          enabled: !disabled[dev.id],
          name: dev.name ?? meta?.name,
          description: dev.description ?? meta?.description,
          feedUrl: dev.feedUrl ?? meta?.feedUrl,
        });
      }
    }
    list.sort((a, b) => a.id.localeCompare(b.id));
    this.installed.set(list);
  }

  /**
   * Checks a feed for a signed `.nshpkg` extension and downloads it via NSH's
   * native updater. The downloaded build takes effect on next app launch.
   */
  async installOrUpdateExtension(
    extensionId: string,
    feedUrl?: string | null,
    locale?: string | null,
  ): Promise<UiExtensionInstallResult> {
    this.lastError.set("");
    try {
      const update = await checkForExtension(extensionId, {
        ...(feedUrl ? { url: feedUrl } : {}),
        ...(locale ? { locale } : {}),
      });
      if (!update) {
        return {
          status: this.installed().some((item) => item.id === extensionId)
            ? "up_to_date"
            : "unavailable",
        };
      }
      this.downloading.update((all) => ({
        ...all,
        [extensionId]: { received: 0, total: update.size ?? null },
      }));
      try {
        await downloadExtension(update, (progress) => {
          this.downloading.update((all) => ({ ...all, [extensionId]: progress }));
        });
      } finally {
        this.downloading.update((all) => {
          const next = { ...all };
          delete next[extensionId];
          return next;
        });
      }
      if (this.uninstalledIds()[extensionId]) {
        const nextUninstalled = { ...this.uninstalledIds() };
        delete nextUninstalled[extensionId];
        this.uninstalledIds.set(nextUninstalled);
      }
      if (feedUrl) {
        this.rememberCatalogMetadata({ [extensionId]: { feedUrl } });
      }
      // On NSH 0.11+, activate the staged extension immediately without restart.
      if (typeof Extensions.install === "function") {
        try {
          this.disposeExtension(extensionId);
          const activation = await Extensions.install(extensionId);
          if (activation.ok) {
            if (this.pendingRestart()[extensionId]) {
              const nextPending = { ...this.pendingRestart() };
              delete nextPending[extensionId];
              this.pendingRestart.set(nextPending);
            }
            this.refreshInstalledList();
            return {
              status: "installed",
              version: update.version,
              build: update.build,
            };
          }
        } catch {
          // Fall back to restart-to-apply if hot activation is unavailable.
        }
      }
      this.pendingRestart.update((all) => ({ ...all, [extensionId]: true }));
      this.refreshInstalledList();
      return {
        status: "downloaded",
        version: update.version,
        build: update.build,
      };
    } catch (error) {
      const message = formatExtensionError(error);
      this.lastError.set(message);
      throw new Error(message);
    }
  }

  private disposeExtension(extensionId: string): void {
    const disposers = this.disposersByExtension.get(extensionId);
    this.disposersByExtension.delete(extensionId);
    if (disposers) {
      for (let i = disposers.length - 1; i >= 0; i -= 1) {
        try {
          disposers[i]();
        } catch {
          // Disposers must not abort cleanup of sibling registrations.
        }
      }
    }
    this.rawRightPanelTabs.update((items) => items.filter((item) => item.extensionId !== extensionId));
    this.rawToolRenderers.update((items) => items.filter((item) => item.extensionId !== extensionId));
    this.rawSidebarSections.update((items) => items.filter((item) => item.extensionId !== extensionId));
    this.rawStatusWidgets.update((items) => items.filter((item) => item.extensionId !== extensionId));
    this.rawTurnFooterWidgets.update((items) => items.filter((item) => item.extensionId !== extensionId));
    this.rawSettingsSections.update((items) => items.filter((item) => item.extensionId !== extensionId));
    this.rawTitleBarWidgets.update((items) => items.filter((item) => item.extensionId !== extensionId));
    this.rawBackgrounds.update((items) => items.filter((item) => item.extensionId !== extensionId));
    this.rawHeroes.update((items) => items.filter((item) => item.extensionId !== extensionId));
    this.rawSkins.update((items) => items.filter((item) => item.extensionId !== extensionId));
  }

  private createScopedApi(extensionId: string, track?: Disposer[]): PigUiApi {
    const registerTracked = (ownerId: string, disposer: Disposer): Disposer => {
      let disposed = false;
      const wrapped: Disposer = () => {
        if (disposed) return;
        disposed = true;
        disposer();
      };
      if (track) {
        track.push(wrapped);
      } else {
        const list = this.disposersByExtension.get(ownerId) ?? [];
        list.push(wrapped);
        this.disposersByExtension.set(ownerId, list);
      }
      return wrapped;
    };

    const getBindings = (): UiExtensionHostBindings => {
      if (!this.bindings) {
        throw new Error("Pig UI extension host is not initialized yet");
      }
      return this.bindings;
    };

    return {
      apiVersion: PIG_UI_EXTENSION_API_VERSION,
      host: this.host,
      locale: () => this.bindings?.locale() ?? "en",
      themeMode: () => this.bindings?.themeMode() ?? "dark",
      activeThemeId: () => this.bindings?.activeThemeId() ?? "pig",
      currentSession: () => this.bindings?.currentSession() ?? null,
      activeWorkspace: () => this.bindings?.activeWorkspace() ?? null,
      installedPlugins: () => this.bindings?.installedPlugins() ?? [],
      activeProvider: () => this.bindings?.activeProvider?.() ?? null,
      sessionStats: () =>
        this.bindings?.sessionStats() ?? {
          totals: {
            turns: 0,
            steps: 0,
            output: 0,
            decodeMs: 0,
            apiMs: 0,
            toolMs: 0,
            toolExecMs: 0,
            toolWallMs: 0,
            userWaitMs: 0,
            compactMs: 0,
            hookMs: 0,
            reviewMs: 0,
            overheadMs: 0,
            ttftMs: 0,
            ttftSteps: 0,
          },
          usage: null,
          breakdown: null,
        },

      registerRightPanelTab: (tab) => {
        const ownerId = inferCallerExtensionId(extensionId);
        const entry: RegisteredRightPanelTab = { ...tab, extensionId: ownerId };
        this.rawRightPanelTabs.update((items) =>
          sortByOrder([...items.filter((item) => item.id !== entry.id), entry]),
        );
        return registerTracked(ownerId, () => {
          this.rawRightPanelTabs.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerToolRenderer: (renderer) => {
        const ownerId = inferCallerExtensionId(extensionId);
        const entry: RegisteredToolRenderer = { ...renderer, extensionId: ownerId };
        this.rawToolRenderers.update((items) => [
          ...items.filter((item) => item.id !== entry.id),
          entry,
        ]);
        return registerTracked(ownerId, () => {
          this.rawToolRenderers.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerSidebarSection: (section) => {
        const ownerId = inferCallerExtensionId(extensionId);
        const entry: RegisteredSidebarSection = { ...section, extensionId: ownerId };
        this.rawSidebarSections.update((items) =>
          sortByOrder([...items.filter((item) => item.id !== entry.id), entry]),
        );
        return registerTracked(ownerId, () => {
          this.rawSidebarSections.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerStatusWidget: (widget) => {
        const ownerId = inferCallerExtensionId(extensionId);
        const entry: RegisteredStatusWidget = { ...widget, extensionId: ownerId };
        this.rawStatusWidgets.update((items) =>
          sortByOrder([...items.filter((item) => item.id !== entry.id), entry]),
        );
        return registerTracked(ownerId, () => {
          this.rawStatusWidgets.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerTurnFooterWidget: (widget) => {
        const ownerId = inferCallerExtensionId(extensionId);
        const entry: RegisteredTurnFooterWidget = { ...widget, extensionId: ownerId };
        this.rawTurnFooterWidgets.update((items) =>
          sortByOrder([...items.filter((item) => item.id !== entry.id), entry]),
        );
        return registerTracked(ownerId, () => {
          this.rawTurnFooterWidgets.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerSettingsSection: (section) => {
        const ownerId = inferCallerExtensionId(extensionId);
        const entry: RegisteredSettingsSection = { ...section, extensionId: ownerId };
        this.rawSettingsSections.update((items) =>
          sortByOrder([...items.filter((item) => item.id !== entry.id), entry]),
        );
        return registerTracked(ownerId, () => {
          this.rawSettingsSections.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerTitleBarWidget: (widget) => {
        const ownerId = inferCallerExtensionId(extensionId);
        const entry: RegisteredTitleBarWidget = { ...widget, extensionId: ownerId };
        this.rawTitleBarWidgets.update((items) =>
          sortByOrder([...items.filter((item) => item.id !== entry.id), entry]),
        );
        return registerTracked(ownerId, () => {
          this.rawTitleBarWidgets.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerBackground: (background) => {
        const ownerId = inferCallerExtensionId(extensionId);
        const entry: RegisteredBackground = { ...background, extensionId: ownerId };
        this.rawBackgrounds.update((items) => [
          ...items.filter((item) => item.id !== entry.id),
          entry,
        ]);
        return registerTracked(ownerId, () => {
          this.rawBackgrounds.update((items) =>
            items.filter((item) => item !== entry),
          );
          if (this.activeBackgroundId() === entry.id) {
            this.activeBackgroundId.set(null);
          }
        });
      },

      registerHero: (hero) => {
        const ownerId = inferCallerExtensionId(extensionId);
        const entry: RegisteredHero = { ...hero, extensionId: ownerId };
        this.rawHeroes.update((items) => [
          ...items.filter((item) => item.id !== entry.id),
          entry,
        ]);
        return registerTracked(ownerId, () => {
          this.rawHeroes.update((items) =>
            items.filter((item) => item !== entry),
          );
          if (this.activeHeroId() === entry.id) {
            this.activeHeroId.set(null);
          }
        });
      },

      registerSkin: (skin) => {
        const ownerId = inferCallerExtensionId(extensionId);
        const entry: RegisteredSkin = {
          ...skin,
          extensionId: ownerId,
          themeId: skinThemeId(ownerId, skin.id),
        };
        this.rawSkins.update((items) => [
          ...items.filter((item) => item.themeId !== entry.themeId),
          entry,
        ]);
        return registerTracked(ownerId, () => {
          this.rawSkins.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      invokeBackend: <T = unknown>(pluginId: string, method: string, params?: unknown) =>
        getBindings().invokeBackend<T>(pluginId, method, params),
      openRightPanelTab: (tabId) => getBindings().openRightPanelTab(tabId),
      setDraft: (text) => getBindings().setDraft(text),
      sendMessage: (text) => {
        const bindings = getBindings();
        if (bindings.sendMessage) return bindings.sendMessage(text);
        bindings.setDraft(text);
        return false;
      },
      showNotice: (message, kind) => getBindings().showNotice(message, kind),
    };
  }
}
