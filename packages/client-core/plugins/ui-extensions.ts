import { signal } from "nsh";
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
  type UiExtensionInstalledPlugin,
  type UiExtensionSessionSnapshot,
  type UiHeroContribution,
  type UiRightPanelTabContribution,
  type UiSessionStatsSnapshot,
  type UiSettingsSectionContribution,
  type UiSidebarSectionContribution,
  type UiStatusWidgetContribution,
  type UiToolRendererContribution,
  type UiTurnFooterWidgetContribution,
} from "../../../sdk/pig-ui-plugin/index";

export type UiExtensionState = ExtensionInfo["state"] | "dev";

export interface UiInstalledExtension {
  readonly id: string;
  readonly version: string;
  readonly build: number;
  readonly api: string;
  readonly state: UiExtensionState;
  readonly source: "nsh" | "dev";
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

export interface UiExtensionHostBindings {
  readonly host: PigUiExtensionHost;
  readonly locale: () => string;
  readonly themeMode: () => "light" | "dark";
  readonly activeThemeId: () => string;
  readonly currentSession: () => UiExtensionSessionSnapshot | null;
  readonly activeWorkspace: () => string | null;
  readonly installedPlugins: () => readonly UiExtensionInstalledPlugin[];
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
  readonly status: "downloaded" | "up_to_date" | "unavailable";
  readonly version?: string;
  readonly build?: number;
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
 * Reactive client-side registry and host runtime for NSH UI extensions (`.nshpkg`)
 * as well as dev/test local extensions.
 */
export class UiExtensionRegistry {
  readonly host: PigUiExtensionHost;
  readonly installed = signal<UiInstalledExtension[]>([]);
  readonly rightPanelTabs = signal<RegisteredRightPanelTab[]>([]);
  readonly toolRenderers = signal<RegisteredToolRenderer[]>([]);
  readonly sidebarSections = signal<RegisteredSidebarSection[]>([]);
  readonly statusWidgets = signal<RegisteredStatusWidget[]>([]);
  readonly turnFooterWidgets = signal<RegisteredTurnFooterWidget[]>([]);
  readonly settingsSections = signal<RegisteredSettingsSection[]>([]);
  readonly backgrounds = signal<RegisteredBackground[]>([]);
  readonly heroes = signal<RegisteredHero[]>([]);
  readonly activeBackgroundId = signal<string | null>(null);
  readonly activeHeroId = signal<string | null>(null);
  readonly pendingRestart = signal<Record<string, boolean>>({});
  readonly downloading = signal<Record<string, UpdateProgress>>({});
  readonly lastError = signal("");

  private bindings: UiExtensionHostBindings | null = null;
  private activated = false;
  private readonly disposersByExtension = new Map<string, Disposer[]>();
  private readonly devExtensions = new Map<string, UiInstalledExtension>();
  private readonly nshErrors = new Map<string, string>();
  private sharedApi: PigUiApi | null = null;

  constructor(host: PigUiExtensionHost) {
    this.host = host;
  }

  /** Attaches host bindings and activates all launcher-loaded NSH extensions once. */
  async activate(bindings: UiExtensionHostBindings): Promise<ExtensionActivation[]> {
    this.bindings = bindings;
    this.sharedApi = this.createScopedApi("nsh.extension");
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

  /**
   * Registers and activates an in-process UI extension (used for local development
   * under `nsh run` and end-to-end automated tests in `nsh test`).
   */
  async registerLocalExtension(
    id: string,
    activateFn: PigUiExtensionActivate,
    meta?: { version?: string; build?: number; api?: string },
  ): Promise<{ ok: boolean; error?: string }> {
    const extensionId = id.trim();
    if (!extensionId) {
      return { ok: false, error: "Extension id must not be empty" };
    }
    this.unregisterLocalExtension(extensionId);
    const disposers: Disposer[] = [];
    this.disposersByExtension.set(extensionId, disposers);
    const api = this.createScopedApi(extensionId, disposers);
    const baseInfo: UiInstalledExtension = {
      id: extensionId,
      version: meta?.version ?? "0.0.0-dev",
      build: meta?.build ?? 1,
      api: meta?.api ?? PIG_UI_EXTENSION_API_VERSION,
      state: "dev",
      source: "dev",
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
    try {
      const runtimeList = Extensions.list();
      const updaterList = installedExtensions();
      const sourceList = runtimeList.length > 0 ? runtimeList : updaterList;
      for (const ext of sourceList) {
        seen.add(ext.id);
        list.push({
          id: ext.id,
          version: ext.version,
          build: ext.build,
          api: ext.api,
          state: ext.state,
          source: "nsh",
          error: this.nshErrors.get(ext.id),
        });
      }
    } catch {
      // Dev runs or platforms without NSH launcher extension metadata.
    }
    for (const dev of this.devExtensions.values()) {
      if (!seen.has(dev.id)) {
        list.push(dev);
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
    if (!disposers) return;
    for (let i = disposers.length - 1; i >= 0; i -= 1) {
      try {
        disposers[i]();
      } catch {
        // Disposers must not abort cleanup of sibling registrations.
      }
    }
  }

  private createScopedApi(extensionId: string, track?: Disposer[]): PigUiApi {
    const registerTracked = (disposer: Disposer): Disposer => {
      let disposed = false;
      const wrapped: Disposer = () => {
        if (disposed) return;
        disposed = true;
        disposer();
      };
      if (track) track.push(wrapped);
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
        const entry: RegisteredRightPanelTab = { ...tab, extensionId };
        this.rightPanelTabs.update((items) =>
          sortByOrder([...items.filter((item) => item.id !== entry.id), entry]),
        );
        return registerTracked(() => {
          this.rightPanelTabs.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerToolRenderer: (renderer) => {
        const entry: RegisteredToolRenderer = { ...renderer, extensionId };
        this.toolRenderers.update((items) => [
          ...items.filter((item) => item.id !== entry.id),
          entry,
        ]);
        return registerTracked(() => {
          this.toolRenderers.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerSidebarSection: (section) => {
        const entry: RegisteredSidebarSection = { ...section, extensionId };
        this.sidebarSections.update((items) =>
          sortByOrder([...items.filter((item) => item.id !== entry.id), entry]),
        );
        return registerTracked(() => {
          this.sidebarSections.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerStatusWidget: (widget) => {
        const entry: RegisteredStatusWidget = { ...widget, extensionId };
        this.statusWidgets.update((items) =>
          sortByOrder([...items.filter((item) => item.id !== entry.id), entry]),
        );
        return registerTracked(() => {
          this.statusWidgets.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerTurnFooterWidget: (widget) => {
        const entry: RegisteredTurnFooterWidget = { ...widget, extensionId };
        this.turnFooterWidgets.update((items) =>
          sortByOrder([...items.filter((item) => item.id !== entry.id), entry]),
        );
        return registerTracked(() => {
          this.turnFooterWidgets.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerSettingsSection: (section) => {
        const entry: RegisteredSettingsSection = { ...section, extensionId };
        this.settingsSections.update((items) =>
          sortByOrder([...items.filter((item) => item.id !== entry.id), entry]),
        );
        return registerTracked(() => {
          this.settingsSections.update((items) =>
            items.filter((item) => item !== entry),
          );
        });
      },

      registerBackground: (background) => {
        const entry: RegisteredBackground = { ...background, extensionId };
        this.backgrounds.update((items) => [
          ...items.filter((item) => item.id !== entry.id),
          entry,
        ]);
        return registerTracked(() => {
          this.backgrounds.update((items) =>
            items.filter((item) => item !== entry),
          );
          if (this.activeBackgroundId() === entry.id) {
            this.activeBackgroundId.set(null);
          }
        });
      },

      registerHero: (hero) => {
        const entry: RegisteredHero = { ...hero, extensionId };
        this.heroes.update((items) => [
          ...items.filter((item) => item.id !== entry.id),
          entry,
        ]);
        return registerTracked(() => {
          this.heroes.update((items) =>
            items.filter((item) => item !== entry),
          );
          if (this.activeHeroId() === entry.id) {
            this.activeHeroId.set(null);
          }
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
