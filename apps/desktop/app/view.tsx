import { Animated, Canvas, Clipboard, Easing, Image, LayoutAnimation, Path2D, View, createAnimatedValue, effect, keymap, lifecycle, linkedSignal, mount, platform, reduceMotion, setFpsEnabled, setTheme, signal, untracked } from "nsh";
import type { JSX, Signal, Theme } from "nsh";
import {
  Button,
  Checkbox,
  Collapsible,
  DatePicker,
  Dialog,
  DiffView,
  Editor,
  Input,
  Popover,
  Progress,
  Radio,
  RadioGroup,
  ResizablePanel,
  ResizablePanelGroup,
  Select,
  Slider,
  Switch,
  Tab,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  Tabs,
  TextView,
  TimeField,
  Toast,
  ToastManager,
  ToastStack,
  Toggle,
  Tree,
} from "nsh/base";
import { Arc, Area, Bar, Dot, Grid, Line, Pie, Plot, PlotAxis } from "nsh/base/plot";
import {
  Controller as NshFlowController,
  NshFlowBackground,
  NshFlowControls,
  NshFlowHandle,
  NshFlowMiniMap,
  NshFlowView,
} from "nsh-flow";
import { Application, Tray, currentWindow } from "nsh/desktop";
import pigTrayIcon from "../assets/icons/pig.svg";
import { AgentStore } from "./store";
import { DesktopConnectionController } from "./desktop-connection";
import {
  countRunningTasks,
  hydrateWindowCloseBehavior,
  shouldPromptBeforeQuit,
  windowCloseBehavior,
} from "./desktop-lifecycle";
import { desktopUpdater } from "./desktop-updater";
import { notify, notifyError } from "./toast";
import { ThemeStore } from "./theme";
import { appLocale, setLanguagePreference, t } from "./i18n";
import { resolveLocalizedLabel } from "../../../sdk/pig-ui-plugin/index";
import {
  UiExtensionRegistry,
  type UiExtensionHostBindings,
} from "../../../packages/client-core/plugins/ui-extensions";
import type { UiContext } from "./ui-context";
import { ExtensionBoundary } from "./components/extension-boundary";
import { Toaster } from "./components/toaster";
import { Sidebar } from "./components/sidebar";
import { TitleBar } from "./components/title-bar";
import { Workspace } from "./components/workspace";
import { RightPanel } from "./components/right-panel";
import { TerminalPanel } from "./components/terminal-panel";
import { SearchPopup, type AppPaletteAction } from "./components/search-popup";
import { QuickOpenPopup } from "./components/quick-open-popup";
import { ShortcutsCheatSheetDialog } from "./components/shortcuts-ui";
import { appShortcuts } from "./shortcuts";
import { TITLE_BAR_HEIGHT, WindowControls, WindowResizeEdges } from "./components/window-controls";
import {
  resolveSettingsTarget,
  SettingsPage,
  type ExtensionsTabId,
  type HostsTabId,
  type SecurityTabId,
  type SettingsPageId,
  type UsageBreakdownTab,
} from "./components/settings/settings-page";
import type { SettingsFocusRequest } from "./components/settings/settings-search";
import { ConfirmDialog } from "./ui/dialog";
import { DaemonRequiredGate } from "./components/daemon-required-overlay";
import { QuitConfirmDialog } from "./components/quit-confirm-dialog";
import {
  SkinWindowOverlay,
  activeSkinOf,
  buildSkinRenderContext,
  hasCustomBackground,
} from "./components/skin-surface";
import { StartupConnectDialog } from "./components/startup-connect-dialog";

function ThemeBackground(props: UiContext) {
  const skinBg = () => {
    const skin = activeSkinOf(props);
    return skin?.background ? skin : null;
  };
  const dynamicBg = () => props.uiExtensions?.activeBackground() ?? null;
  const background = () => props.themeStore.background();
  const renderStatic = () => (
    <If when={background()}>
      {(value) => {
        const background = value();
        return (
          <View class="absolute inset-0 pointer-events-none">
            <Image
              src={background.asset}
              class={props.themeStore.classes(
                "app.background",
                `absolute inset-0 ${background.blur ? `blur-[${background.blur}px]` : ""}`,
              )}
              style={props.themeStore.styles("app.background", { objectFit: "cover", opacity: background.opacity ?? 1 })}
            />
            <If when={background.overlay}>
              <View class={`absolute inset-0 ${background.overlay ?? ""}`} />
            </If>
          </View>
        );
      }}
    </If>
  );
  const renderDynamicOrStatic = () => (
    <>
      <If when={dynamicBg()}>
        {(entry) => (
          <View testID={`extension-background-${entry().id}`} class="absolute inset-0 pointer-events-none">
            <ExtensionBoundary
              extensionId={entry().extensionId}
              slot={`background:${entry().id}`}
              silent
              fallback={renderStatic}
              render={() =>
                entry().render({
                  api: props.uiExtensions!.apiFor(entry().extensionId),
                  extensionId: entry().extensionId,
                  themeMode: props.themeStore.resolvedMode(),
                  reducedMotion: reduceMotion(),
                })
              }
            />
          </View>
        )}
      </If>
      <If when={!dynamicBg()}>{renderStatic()}</If>
    </>
  );
  return (
    <>
      <If when={skinBg()}>
        {(skin) => (
          <View testID={`skin-background-${skin().id}`} class="absolute inset-0 pointer-events-none">
            <ExtensionBoundary
              extensionId={skin().extensionId}
              slot={`skin-background:${skin().id}`}
              silent
              fallback={renderDynamicOrStatic}
              render={() => skin().background!(buildSkinRenderContext(props, skin()))}
            />
          </View>
        )}
      </If>
      <If when={!skinBg()}>{renderDynamicOrStatic()}</If>
    </>
  );
}

function AnimatedResizablePanel(props: {
  side: "left" | "right" | "bottom";
  open: boolean;
  size: number;
  minSize: number;
  expanded?: boolean;
  animating: Signal<boolean>;
  onResize: (size: number) => void;
  children: JSX.Element;
}) {
  const direction = props.side === "left" ? -1 : 1;
  let prevOpen = props.open;
  const presented = linkedSignal(() => {
    const open = props.open;
    if (open) {
      prevOpen = true;
      return true;
    }
    const stayPresented = prevOpen && !reduceMotion();
    prevOpen = false;
    return stayPresented;
  });
  const animating = props.animating;
  const slide = createAnimatedValue(props.open ? 0 : direction * props.size);
  let shown = props.open;
  let generation = 0;
  effect(() => {
    const open = props.open;
    if (shown === open) return;
    shown = open;
    const size = untracked(() => props.size);
    generation += 1;
    const current = generation;
    if (reduceMotion()) {
      slide.set(open ? 0 : direction * size);
      queueMicrotask(() => {
        if (generation === current) animating.set(false);
      });
      return;
    }
    const finish = () => {
      if (generation !== current) return;
      animating.set(false);
      presented.set(open);
    };
    queueMicrotask(() => {
      if (generation === current) animating.set(true);
    });
    LayoutAnimation.configureNext({ duration: 220, update: { type: "easeOut" } });
    Animated.timing(slide, {
      toValue: open ? 0 : direction * size,
      duration: 220,
      easing: Easing.bezier(0, 0, 0.58, 1),
    }).start();
    setTimeout(finish, 220);
  });
  return (
    <ResizablePanel
      size={props.expanded ? null : props.open ? props.size : 0}
      minSize={props.expanded ? 0 : props.open ? props.minSize : 0}
      fixed={!props.expanded}
      visible={presented()}
      onResize={({ size }) => props.onResize(size)}
    >
      <View
        class="relative h-full w-full overflow-hidden"
        importantForAccessibility={props.open ? "yes" : "no-hide-descendants"}
      >
        <View
          class={props.side === "bottom" ? "absolute bottom-0 left-0" : "absolute bottom-0 top-0"}
          style={props.side === "bottom"
            ? { left: 0, width: "100%", height: animating() ? props.size : "100%", transform: [{ translateY: slide }] }
            : props.side === "left"
              ? { left: 0, width: animating() ? props.size : "100%", transform: [{ translateX: slide }] }
              : { right: 0, width: animating() ? props.size : "100%", transform: [{ translateX: slide }] }}
        >
          {props.children}
        </View>
      </View>
    </ResizablePanel>
  );
}

const HANDLE_THUMB = "h-11 w-[3px] rounded-full bg-muted-foreground opacity-0 scale-y-0 transition duration-150 ease-out group-hover:opacity-40 group-hover:scale-y-[0.45] group-active:opacity-90 group-active:scale-y-100";
const HANDLE_THUMB_HIDDEN = "h-11 w-[3px] rounded-full bg-muted-foreground opacity-0 scale-y-0";

function App(props: UiContext & { selftest?: boolean }) {
  const { store, themeStore } = props;
  const isSelftest = Boolean(props.selftest || !props.desktopConn);
  const sidebarVisible = signal(true);
  const sidebarWidth = signal(220);
  const sidebarAnimating = signal(false);
  const rightVisible = signal(false);
  const settingsVisible = signal(false);
  const rightMaximized = linkedSignal(() => {
    void rightVisible();
    void settingsVisible();
    return false;
  });
  const windowWidth = signal(0);
  const rightWidth = signal(300);
  const maxRightWidth = () => {
    const total = windowWidth();
    if (total <= 0) return 560;
    const left = sidebarVisible() ? sidebarWidth() : 0;
    return Math.max(280, Math.floor(total - left - 482));
  };
  const effectiveRightWidth = () => Math.min(rightWidth(), maxRightWidth());
  const rightAnimating = signal(false);
  const terminalVisible = signal(false);
  const terminalHeight = signal(300);
  const terminalAnimating = signal(false);
  const terminalStarted = signal(false);
  const settingsPage = signal<SettingsPageId>("general");
  const extensionsTab = signal<ExtensionsTabId>("mcp");
  const hostsTab = signal<HostsTabId>("devices");
  const securityTab = signal<SecurityTabId>("sandbox");
  const usageTab = signal<UsageBreakdownTab>("providers");
  const usageSessionId = signal<string | null>(null);
  const usageNavNonce = signal(0);
  const diagnosticsOpenNonce = signal(0);
  const settingsFocus = signal<SettingsFocusRequest | null>(null);
  let settingsFocusNonce = 0;
  const searchVisible = signal(false);
  const quickOpenVisible = signal(false);
  const shortcutsVisible = signal(false);
  const quitConfirmOpen = signal(false);
  const quitConfirmCount = signal(0);
  const mainWindow = (() => {
    try {
      return currentWindow();
    } catch {
      return null;
    }
  })();
  let quittingNow = false;

  const restoreMainWindow = () => {
    try {
      mainWindow?.show();
      mainWindow?.focus();
    } catch {
      // Ignore in headless tests or unsupported hosts.
    }
  };

  const hideToTray = () => {
    try {
      mainWindow?.hide();
    } catch {
      // Ignore in headless tests or unsupported hosts.
    }
  };

  const performQuit = () => {
    if (quittingNow) return;
    quittingNow = true;
    quitConfirmOpen.set(false);
    try {
      Tray.set(null);
    } catch {
      // Ignore teardown races.
    }
    store.agent.dispose();
    try {
      Application.quit();
    } catch {
      // Ignore in headless tests or unsupported hosts.
    }
  };

  const requestAppQuit = async () => {
    if (quittingNow) return;
    if (isSelftest) {
      performQuit();
      return;
    }
    const { prompt, runningCount } = await shouldPromptBeforeQuit(store);
    if (prompt) {
      restoreMainWindow();
      quitConfirmCount.set(runningCount);
      quitConfirmOpen.set(true);
      return;
    }
    performQuit();
  };

  const handleWindowClosePress = () => {
    if (isSelftest) {
      performQuit();
      return;
    }
    if (windowCloseBehavior() === "minimize_to_tray") {
      hideToTray();
      return;
    }
    void requestAppQuit();
  };

  const openAppUpdatesFromTray = () => {
    restoreMainWindow();
    searchVisible.set(false);
    quickOpenVisible.set(false);
    shortcutsVisible.set(false);
    settingsPage.set("general");
    settingsFocusNonce += 1;
    settingsFocus.set({ anchor: "app-update", nonce: settingsFocusNonce });
    settingsVisible.set(true);
  };
  const projectTrust = () => {
    const hooks = store.projectHooks();
    const channelId = store.activeTeamChannelId();
    if (channelId) {
      for (const [sessionId, notice] of Object.entries(hooks)) {
        if (notice && store.sessionChannelId(sessionId) === channelId) {
          return { sessionId, notice };
        }
      }
      return null;
    }
    const currentId = store.current();
    if (currentId) {
      const notice = hooks[currentId];
      return notice ? { sessionId: currentId, notice } : null;
    }
    const activePath = store.projectTrustTargetPath();
    const workspaceKey = activePath ? `workspace:${activePath}` : "";
    const notice = workspaceKey ? hooks[workspaceKey] : null;
    return notice ? { sessionId: workspaceKey, notice } : null;
  };
  const panelsAnimating = () => sidebarAnimating() || rightAnimating();
  const rightExpanded = () => rightMaximized() && rightVisible() && !settingsVisible();
  const toggleSidebar = (visible: boolean) => {
    sidebarVisible.set(visible);
  };
  const toggleRight = () => {
    if (!rightVisible() && store.workMode() === "bot") {
      const ch = store.activeTeamChannel();
      if (ch) {
        store.openTeamPanel(ch.channel_id);
        return;
      }
      const bot = store.activeBot();
      if (bot) {
        store.openBotInspector(bot.bot_id);
        return;
      }
    }
    rightVisible.update((visible) => !visible);
  };
  const toggleTerminal = () => {
    terminalStarted.set(true);
    terminalVisible.update((visible) => !visible);
  };
  effect(() => {
    queueMicrotask(() => {
      if (props.desktopConn) {
        void props.desktopConn.bootstrap();
      } else {
        store.start();
      }
    });
  });
  effect(() => {
    const foreground = lifecycle() === "active" && !settingsVisible();
    queueMicrotask(() => store.setAppForeground(foreground));
  });
  effect(() => {
    if (isSelftest) return;
    queueMicrotask(() => {
      void hydrateWindowCloseBehavior();
      void desktopUpdater.hydratePreferences();
    });
    try {
      Application.setQuitMode("explicit");
    } catch {
      // Ignore in headless tests or unsupported hosts.
    }
    const stops: (() => void)[] = [
      desktopUpdater.startAutoChecks({ disabled: isSelftest }),
    ];
    try {
      stops.push(Application.on("quit", () => {
        store.agent.dispose();
      }));
    } catch {
      // Ignore.
    }
    try {
      stops.push(Application.on("quitRequest", () => {
        void requestAppQuit();
      }));
    } catch {
      // Ignore.
    }
    try {
      stops.push(Application.on("reopen", () => {
        restoreMainWindow();
      }));
    } catch {
      // Ignore.
    }
    try {
      if (mainWindow) {
        stops.push(mainWindow.on("closePress", () => {
          handleWindowClosePress();
        }));
      }
    } catch {
      // Ignore.
    }
    return () => {
      for (const stop of stops) {
        try {
          stop();
        } catch {
          // Ignore teardown errors.
        }
      }
      try {
        Tray.set(null);
      } catch {
        // Ignore.
      }
    };
  });
  effect(() => {
    if (isSelftest) return;
    void appLocale();
    const runningCount = countRunningTasks(store);
    try {
      Tray.set({
        icon: pigTrayIcon,
        tooltip: runningCount > 0
          ? t("window.tray.tooltip_running", { count: runningCount })
          : t("window.tray.tooltip"),
        onClick: () => restoreMainWindow(),
        menu: [
          {
            label: runningCount > 0
              ? t("window.tray.status_running", { count: runningCount })
              : t("window.tray.status_idle"),
            disabled: true,
          },
          { type: "separator" },
          {
            label: t("window.tray.show"),
            onSelect: () => restoreMainWindow(),
          },
          {
            label: t("window.tray.check_updates"),
            onSelect: () => openAppUpdatesFromTray(),
          },
          { type: "separator" },
          {
            label: t("window.tray.quit"),
            onSelect: () => void requestAppQuit(),
          },
        ],
      });
    } catch {
      // Ignore in headless tests or unsupported hosts.
    }
  });
  effect(() => {
    if (!isSelftest) return;
    try {
      return Application.on("quit", () => {
        store.agent.dispose();
      });
    } catch {
      return undefined;
    }
  });
  effect(() => {
    store.notifications.syncBadge(store.totalBadgeCount());
  });
  effect(() => store.notifications.listenPress((id, target) => {
    searchVisible.set(false);
    settingsVisible.set(false);
    try {
      currentWindow()?.focus();
    } catch {
      // Ignore focus errors in headless tests or unsupported hosts.
    }
    store.openNotificationTarget(id, target);
  }));
  effect(() => {
    void store.agent.setPluginLocale(appLocale()).catch(() => {});
  });
  effect(() => {
    const target = store.pluginNavigation();
    if (!target) return;
    queueMicrotask(() => {
      if (store.pluginNavigation() !== target) return;
      if (target === "main") {
        settingsVisible.set(false);
      } else {
        const resolved = resolveSettingsTarget(target);
        if (resolved) {
          settingsPage.set(resolved.page);
          if (resolved.extensionsTab) extensionsTab.set(resolved.extensionsTab);
          if (resolved.hostsTab) hostsTab.set(resolved.hostsTab);
          if (resolved.securityTab) securityTab.set(resolved.securityTab);
          if (resolved.usageTab) {
            usageTab.set(resolved.usageTab);
            usageSessionId.set(resolved.usageSessionId ?? null);
            usageNavNonce.update((n) => n + 1);
          }
          settingsVisible.set(true);
        }
      }
      store.pluginNavigation.set(null);
    });
  });
  effect(() => {
    const request = store.rightPanelRequest();
    if (!request) return;
    queueMicrotask(() => {
      if (store.rightPanelRequest() !== request) return;
      settingsVisible.set(false);
      if (request.kind === "files") {
        const desired = Math.min(560, maxRightWidth());
        if (effectiveRightWidth() < desired) {
          rightWidth.set(desired);
        }
      }
      rightVisible.set(true);
    });
  });
  effect(() => {
    const config = store.config();
    if (!config) return;
    queueMicrotask(() => {
      if (store.config() !== config) return;
      themeStore.hydrate(config.theme, config.theme_mode);
      setLanguagePreference(config.language === "zh-CN" || config.language === "en" ? config.language : "system");
    });
  });
  effect(() => {
    const pluginThemes = store.pluginThemes();
    queueMicrotask(() => {
      if (store.pluginThemes() !== pluginThemes) return;
      themeStore.syncPlugins(pluginThemes);
    });
  });
  effect(() => {
    const skins = props.uiExtensions?.skins() ?? [];
    const locale = appLocale();
    queueMicrotask(() => {
      if ((props.uiExtensions?.skins() ?? []) !== skins || appLocale() !== locale) return;
      themeStore.syncSkins(
        skins.map((skin) => ({
          id: skin.themeId,
          name: resolveLocalizedLabel(skin.name, locale) || skin.id,
          description: skin.description ? resolveLocalizedLabel(skin.description, locale) : undefined,
          source: "skin" as const,
          mode: skin.mode,
          cssVars: skin.cssVars ?? {},
          parts: skin.parts,
          previewColors: skin.previewColors,
          extensionId: skin.extensionId,
          skinId: skin.id,
        })),
      );
    });
  });
  effect(() => {
    queueMicrotask(() => {
      void themeStore.hydrateDisplayPrefs();
      void appShortcuts.hydrate();
    });
  });
  effect(() => {
    const msg = store.globalError();
    if (!msg) return;
    if (props.desktopConn && store.connectionState() !== "connected") return;
    queueMicrotask(() => {
      if (store.globalError() !== msg) return;
      notifyError(msg);
      store.globalError.set("");
    });
  });

  effect(() => {
    const msg = store.themeError();
    if (!msg) return;
    queueMicrotask(() => {
      if (store.themeError() !== msg) return;
      notifyError(msg);
      store.themeError.set("");
    });
  });

  effect(() => {
    const msg = store.subagentsError();
    if (!msg) return;
    queueMicrotask(() => {
      if (store.subagentsError() !== msg) return;
      notifyError(msg, { testID: "subagents-error" });
      store.subagentsError.set("");
    });
  });

  effect(() => {
    const msg = store.remoteDevicesError();
    if (!msg) return;
    queueMicrotask(() => {
      if (store.remoteDevicesError() !== msg) return;
      notifyError(msg, { testID: "remote-devices-error" });
      store.remoteDevicesError.set("");
    });
  });

  effect(() => {
    const msg = store.relayError();
    if (!msg) return;
    queueMicrotask(() => {
      if (store.relayError() !== msg) return;
      notifyError(msg, { testID: "remote-error" });
      store.relayError.set("");
    });
  });

  let appliedShowFps: boolean | null = null;
  effect(() => {
    const cfg = store.config();
    if (!cfg) return;
    const showFps = Boolean(cfg.developer?.show_fps);
    if (appliedShowFps === null) {
      appliedShowFps = showFps;
      if (showFps) setFpsEnabled(true);
      return;
    }
    if (showFps !== appliedShowFps) {
      appliedShowFps = showFps;
      setFpsEnabled(showFps);
    }
  });
  const nativeWindowGlass = () =>
    themeStore.windowGlass() &&
    !hasCustomBackground(props) &&
    (platform.os === "windows" || platform.os === "macos");
  effect(() => {
    const backdrop = nativeWindowGlass()
      ? (platform.os === "windows" ? "popover" : "sidebar")
      : "none";
    try {
      currentWindow()?.set({ backdrop });
    } catch {
      // Ignore in headless tests or unsupported hosts.
    }
  });
  effect(() => {
    const hasPendingAttention =
      Object.values(store.approvals()).some((list) => list.length > 0) ||
      Object.values(store.questions()).some((q) => Boolean(q));
    const hasRunning = Object.values(store.running()).some(Boolean);
    const progress = hasPendingAttention
      ? { state: "paused" as const, value: 1 }
      : hasRunning
        ? { state: "indeterminate" as const }
        : null;
    try {
      currentWindow()?.set({ progress });
    } catch {
      // Ignore in headless tests or unsupported hosts.
    }
  });
  effect(() => {
    const serialized = themeStore.serialized();
    queueMicrotask(() => {
      try {
        setTheme(JSON.parse(serialized) as Theme);
      } catch (cause) {
        const message = cause instanceof Error ? cause.message : String(cause);
        store.themeError.set(message);
      }
    });
  });
  const openSettingsTarget = (
    page: SettingsPageId,
    options?: {
      extensionsTab?: ExtensionsTabId;
      hostsTab?: HostsTabId;
      securityTab?: SecurityTabId;
      usageTab?: UsageBreakdownTab;
      usageSessionId?: string | null;
      anchor?: string;
      expandDiagnostics?: boolean;
    },
  ) => {
    searchVisible.set(false);
    quickOpenVisible.set(false);
    shortcutsVisible.set(false);
    settingsPage.set(page);
    if (options?.extensionsTab) extensionsTab.set(options.extensionsTab);
    if (options?.hostsTab) hostsTab.set(options.hostsTab);
    if (options?.securityTab) securityTab.set(options.securityTab);
    if (options?.usageTab !== undefined || options?.usageSessionId !== undefined) {
      if (options?.usageTab) usageTab.set(options.usageTab);
      usageSessionId.set(options?.usageSessionId ?? null);
      usageNavNonce.update((n) => n + 1);
    }
    if (options?.expandDiagnostics) {
      diagnosticsOpenNonce.update((n) => n + 1);
    }
    if (options?.anchor) {
      settingsFocusNonce += 1;
      settingsFocus.set({ anchor: options.anchor, nonce: settingsFocusNonce });
    }
    settingsVisible.set(true);
  };
  const openLocalDaemonSettings = () => {
    openSettingsTarget("general", { anchor: "local-daemon" });
  };

  const paletteActions = (): AppPaletteAction[] => {
    const actions: AppPaletteAction[] = [
      {
        id: "new-session",
        title: t("search.actions.new_session"),
        keywords: "new chat task session",
        shortcut: appShortcuts.bindingFor("new_session"),
        icon: "plus",
        run: () => {
          settingsVisible.set(false);
          store.newTask();
        },
      },
      {
        id: "new-worktree",
        title: t("search.actions.new_worktree"),
        keywords: "worktree git branch isolate",
        icon: "git-branch",
        run: () => {
          settingsVisible.set(false);
          store.heroWorktree.set(true);
          store.newTask();
        },
      },
      {
        id: "quick-open",
        title: t("search.actions.quick_open"),
        keywords: "file open workspace path quick",
        shortcut: appShortcuts.bindingFor("quick_open"),
        icon: "file-code",
        run: () => {
          settingsVisible.set(false);
          quickOpenVisible.set(true);
        },
      },
      {
        id: "toggle-sidebar",
        title: t("search.actions.toggle_sidebar"),
        keywords: "sidebar panel left",
        shortcut: appShortcuts.bindingFor("toggle_sidebar"),
        icon: "panel-left",
        run: () => sidebarVisible.update((visible) => !visible),
      },
      {
        id: "toggle-right",
        title: t("search.actions.toggle_right"),
        keywords: "right panel git diff inspector",
        shortcut: appShortcuts.bindingFor("toggle_right_panel"),
        icon: "panel-right",
        run: () => {
          if (settingsVisible()) settingsVisible.set(false);
          toggleRight();
        },
      },
      {
        id: "open-git-changes",
        title: t("search.actions.open_git_changes"),
        keywords: "git diff changes pr commit stage",
        icon: "git-pull-request",
        run: () => {
          settingsVisible.set(false);
          rightVisible.set(true);
          store.openChanges();
        },
      },
      {
        id: "toggle-terminal",
        title: t("search.actions.toggle_terminal"),
        keywords: "terminal shell console bottom",
        shortcut: appShortcuts.bindingFor("toggle_terminal"),
        icon: "terminal",
        run: () => {
          if (settingsVisible()) settingsVisible.set(false);
          toggleTerminal();
        },
      },
      {
        id: "toggle-theme-mode",
        title: t("search.actions.toggle_theme_mode"),
        keywords: "theme dark light mode appearance",
        icon: "sun",
        run: () => {
          const next = themeStore.resolvedMode() === "dark" ? "light" : "dark";
          themeStore.setMode(next);
          store.saveThemePreference(themeStore.activeId(), next);
        },
      },
      {
        id: "open-shortcuts",
        title: t("search.actions.open_shortcuts"),
        keywords: "keyboard shortcuts hotkeys keybindings help",
        shortcut: appShortcuts.bindingFor("shortcut_cheatsheet"),
        icon: "keyboard",
        run: () => shortcutsVisible.set(true),
      },
      {
        id: "settings-general",
        title: t("search.actions.open_settings_general"),
        keywords: "settings general language fonts scale fps diagnostics",
        shortcut: appShortcuts.bindingFor("open_settings"),
        icon: "settings",
        run: () => openSettingsTarget("general"),
      },
      {
        id: "settings-appearance",
        title: t("search.actions.open_settings_appearance"),
        keywords: "appearance theme dark light motion background glass",
        icon: "palette",
        run: () => openSettingsTarget("appearance"),
      },
      {
        id: "settings-shortcuts",
        title: t("search.actions.open_settings_shortcuts"),
        keywords: "shortcuts keybindings hotkeys keyboard",
        icon: "keyboard",
        run: () => openSettingsTarget("shortcuts"),
      },
      {
        id: "settings-models",
        title: t("search.actions.open_settings_models"),
        keywords: "settings models providers api key",
        icon: "cpu",
        run: () => openSettingsTarget("models"),
      },
      {
        id: "settings-usage",
        title: t("search.actions.open_settings_usage"),
        keywords: "usage billing cost tokens quota",
        icon: "activity",
        run: () => openSettingsTarget("usage"),
      },
      {
        id: "settings-usage-logs",
        title: t("search.actions.open_settings_usage_logs"),
        keywords: "usage api logs request details trace tokens debug",
        icon: "list",
        run: () => openSettingsTarget("usage", { usageTab: "logs", usageSessionId: null }),
      },
      ...(store.current()
        ? [{
            id: "session-api-logs",
            title: t("search.actions.inspect_session_api_logs"),
            keywords: "session api calls usage logs request details trace",
            icon: "file-text" as const,
            run: () =>
              openSettingsTarget("usage", {
                usageTab: "logs",
                usageSessionId: store.current(),
              }),
          }]
        : []),
      {
        id: "settings-tools",
        title: t("search.actions.open_settings_tools"),
        keywords: "tools code mode browser automation cdp desktop computer use",
        icon: "terminal",
        run: () => openSettingsTarget("tools"),
      },
      {
        id: "settings-security",
        title: t("search.actions.open_settings_security"),
        keywords: "security sandbox permissions guardian trust rules",
        icon: "shield-check",
        run: () => openSettingsTarget("security"),
      },
      {
        id: "settings-hooks",
        title: t("search.actions.open_settings_hooks"),
        keywords: "hooks lifecycle shell automation",
        icon: "sliders-horizontal",
        run: () => openSettingsTarget("extensions", { extensionsTab: "hooks" }),
      },
      {
        id: "settings-plugins",
        title: t("search.actions.open_settings_plugins"),
        keywords: "plugins extensions marketplace",
        icon: "blocks",
        run: () => openSettingsTarget("extensions", { extensionsTab: "plugins" }),
      },
    ];

    const hasQuotaPlugin = store
      .pluginPackages()
      .some((pkg) => pkg.id === "com.pigcode.ext.provider-quotas" && pkg.enabled);
    if (hasQuotaPlugin) {
      actions.push({
        id: "refresh-quotas",
        title: t("search.actions.refresh_quotas"),
        keywords: "quota balance provider refresh",
        icon: "refresh-cw",
        run: () => {
          void store.refreshProviderQuotas();
        },
      });
    }

    for (const provider of store.config()?.providers ?? []) {
      if (!provider.enabled) continue;
      for (const model of provider.models) {
        if (!model.enabled) continue;
        actions.push({
          id: `model:${provider.id}:${model.id}`,
          title: t("search.actions.switch_model", {
            model: typeof model.display_name === "string" && model.display_name ? model.display_name : model.id,
          }),
          detail: t("search.actions.switch_model_detail", { provider: provider.name }),
          keywords: `model switch ${provider.name} ${model.id}`,
          icon: "sparkles",
          run: () => {
            settingsVisible.set(false);
            store.selectModel(provider.id, model.id);
          },
        });
      }
    }

    return actions;
  };

  effect(() => {
    if (appShortcuts.recording()) return;
    const bindings: Record<string, () => void> = {
      [appShortcuts.bindingFor("command_palette")]: () => {
        quickOpenVisible.set(false);
        shortcutsVisible.set(false);
        searchVisible.update((visible) => !visible);
      },
      [appShortcuts.bindingFor("quick_open")]: () => {
        searchVisible.set(false);
        shortcutsVisible.set(false);
        quickOpenVisible.update((visible) => !visible);
      },
      [appShortcuts.bindingFor("new_session")]: () => {
        searchVisible.set(false);
        quickOpenVisible.set(false);
        shortcutsVisible.set(false);
        settingsVisible.set(false);
        store.newTask();
      },
      [appShortcuts.bindingFor("toggle_sidebar")]: () => sidebarVisible.update((visible) => !visible),
      [appShortcuts.bindingFor("toggle_right_panel")]: () => {
        if (settingsVisible()) settingsVisible.set(false);
        toggleRight();
      },
      [appShortcuts.bindingFor("toggle_terminal")]: () => {
        if (settingsVisible()) settingsVisible.set(false);
        toggleTerminal();
      },
      [appShortcuts.bindingFor("open_settings")]: () => {
        searchVisible.set(false);
        quickOpenVisible.set(false);
        shortcutsVisible.set(false);
        settingsVisible.update((visible) => !visible);
      },
      [appShortcuts.bindingFor("shortcut_cheatsheet")]: () => {
        searchVisible.set(false);
        quickOpenVisible.set(false);
        shortcutsVisible.update((visible) => !visible);
      },
      [appShortcuts.bindingFor("zoom_in")]: () => themeStore.stepFontScale(1),
      [appShortcuts.bindingFor("zoom_out")]: () => themeStore.stepFontScale(-1),
      [appShortcuts.bindingFor("zoom_reset")]: () => themeStore.setFontScalePref(1),
    };
    return keymap.bind(bindings, { when: "always", overFocused: true });
  });
  return (
    <View
      style={themeStore.styles("app.root")}
      class={themeStore.classes(
        "app.root",
        `relative flex-1 ${nativeWindowGlass() ? "bg-transparent" : "bg-background"} text-foreground selection:bg-selection pt-[env(safe-area-inset-top)] pr-[env(safe-area-inset-right)] pb-[env(safe-area-inset-bottom)] pl-[env(safe-area-inset-left)]`,
      )}
    >
      <ThemeBackground {...props} />
      <View
        class="relative flex-1"
        onLayout={({ bounds }) => {
          if (bounds.size.width > 0) windowWidth.set(bounds.size.width);
        }}
      >
        <ResizablePanelGroup
          class="flex-1"
          disabled={panelsAnimating()}
          handleClass={panelsAnimating() ? "w-px bg-transparent" : "w-px bg-border"}
          handleThumbClass={panelsAnimating() ? HANDLE_THUMB_HIDDEN : HANDLE_THUMB}
          handleAccessibilityLabel="Resize the sidebar"
        >
          <AnimatedResizablePanel
            side="left"
            open={sidebarVisible()}
            size={sidebarWidth()}
            minSize={200}
            animating={sidebarAnimating}
            onResize={(width) => sidebarWidth.set(width)}
          >
            <Sidebar
              {...props}
              mode={settingsVisible() ? "settings" : "workspace"}
              settingsPage={settingsPage()}
              onNavigateSettings={(page) => {
                settingsPage.set(page);
                settingsVisible.set(true);
              }}
              onNavigateSettingsTarget={(target) => {
                openSettingsTarget(target.page, target);
              }}
              onBackSettings={() => settingsVisible.set(false)}
              onToggle={() => toggleSidebar(false)}
              onOpenSettings={() => settingsVisible.set(true)}
              onOpenUpdateSettings={() => openSettingsTarget("general", { anchor: "app-update" })}
              onOpenSearch={() => searchVisible.set(true)}
            />
          </AnimatedResizablePanel>
          <ResizablePanel minSize={480} visible={!rightExpanded()}>
            <View
              style={themeStore.styles("app.content")}
              class={themeStore.classes("app.content", `min-w-0 flex-1 ${nativeWindowGlass() ? "bg-background/94" : ""}`)}
            >
              <TitleBar
                {...props}
                sidebarVisible={sidebarVisible()}
                settingsVisible={settingsVisible()}
                rightPanelShown={rightVisible() && !settingsVisible()}
                terminalVisible={terminalVisible()}
                onToggleSidebar={() => toggleSidebar(true)}
                onToggleRight={toggleRight}
                onToggleTerminal={toggleTerminal}
              />
              <ResizablePanelGroup
                axis="vertical"
                class="min-h-0 flex-1"
                disabled={terminalAnimating()}
                handleClass={terminalAnimating() ? "h-px w-full bg-transparent" : "h-px w-full bg-border"}
                handleThumbClass={terminalAnimating() ? HANDLE_THUMB_HIDDEN : HANDLE_THUMB}
                handleAccessibilityLabel="Resize the terminal"
              >
                <ResizablePanel minSize={160}>
                  <View class="min-h-0 flex-1">
                    <If when={!settingsVisible()}>
                      <DaemonRequiredGate
                        store={store}
                        themeStore={themeStore}
                        desktopConn={props.desktopConn}
                        onOpenLocalDaemonSettings={openLocalDaemonSettings}
                      >
                        <Workspace {...props} />
                      </DaemonRequiredGate>
                    </If>
                    <If when={settingsVisible()}>
                      <SettingsPage
                        {...props}
                        page={settingsPage()}
                        extensionsTab={extensionsTab()}
                        hostsTab={hostsTab()}
                        securityTab={securityTab()}
                        usageTab={usageTab()}
                        usageSessionId={usageSessionId()}
                        usageNavNonce={usageNavNonce()}
                        diagnosticsOpenNonce={diagnosticsOpenNonce()}
                        settingsFocus={settingsFocus()}
                        onSelectExtensionsTab={(tab) => extensionsTab.set(tab)}
                        onSelectHostsTab={(tab) => hostsTab.set(tab)}
                        onSelectSecurityTab={(tab) => securityTab.set(tab)}
                        onOpenLocalDaemonSettings={openLocalDaemonSettings}
                        onCloseSettings={() => settingsVisible.set(false)}
                      />
                    </If>
                  </View>
                </ResizablePanel>
                <If when={terminalStarted()}>
                  <AnimatedResizablePanel
                    side="bottom"
                    open={terminalVisible() && !settingsVisible()}
                    size={terminalHeight()}
                    minSize={100}
                    animating={terminalAnimating}
                    onResize={(height) => terminalHeight.set(height)}
                  >
                    <DaemonRequiredGate
                      store={store}
                      themeStore={themeStore}
                      desktopConn={props.desktopConn}
                      onOpenLocalDaemonSettings={openLocalDaemonSettings}
                    >
                      <TerminalPanel {...props} onClose={toggleTerminal} />
                    </DaemonRequiredGate>
                  </AnimatedResizablePanel>
                </If>
              </ResizablePanelGroup>
            </View>
          </ResizablePanel>
          <AnimatedResizablePanel
            side="right"
            open={rightVisible() && !settingsVisible()}
            size={effectiveRightWidth()}
            minSize={280}
            expanded={rightExpanded()}
            animating={rightAnimating}
            onResize={(width) => rightWidth.set(width)}
          >
            <DaemonRequiredGate
              store={store}
              themeStore={themeStore}
              desktopConn={props.desktopConn}
              onOpenLocalDaemonSettings={openLocalDaemonSettings}
            >
              <RightPanel
                {...props}
                onClose={toggleRight}
                maximized={rightExpanded()}
                onToggleMaximize={() => rightMaximized.update((maximized) => !maximized)}
                sidebarVisible={sidebarVisible()}
                onToggleSidebar={() => toggleSidebar(true)}
              />
            </DaemonRequiredGate>
          </AnimatedResizablePanel>
        </ResizablePanelGroup>
      </View>
      <SkinWindowOverlay {...props} />
      <If when={searchVisible()}>
        <SearchPopup
          {...props}
          actions={paletteActions()}
          onClose={() => searchVisible.set(false)}
          onNavigate={() => settingsVisible.set(false)}
        />
      </If>
      <If when={quickOpenVisible()}>
        <QuickOpenPopup
          {...props}
          onClose={() => quickOpenVisible.set(false)}
          onOpenPreview={(path) => {
            settingsVisible.set(false);
            rightVisible.set(true);
            store.openFile(path);
          }}
        />
      </If>
      <If when={shortcutsVisible()}>
        <ShortcutsCheatSheetDialog
          onClose={() => shortcutsVisible.set(false)}
          onOpenSettings={() => openSettingsTarget("shortcuts")}
        />
      </If>
      <If when={projectTrust()}>
        {(prompt) => (
          <ConfirmDialog
            testID="project-trust-dialog"
            title={t("messages.trust_project.title")}
            description={t("messages.trust_project.description", { path: prompt().notice.path })}
            cancelLabel={t("messages.trust_project.not_now")}
            confirmLabel={t("messages.trust_project.confirm")}
            onCancel={() => store.dismissProjectHooks(prompt().sessionId)}
            onConfirm={() => {
              store.trustWorkspace(prompt().notice.path);
              store.dismissProjectHooksForPath(prompt().notice.path);
            }}
          />
        )}
      </If>
      <If when={Boolean(props.desktopConn && props.desktopConn.pickerOpen())}>
        <StartupConnectDialog controller={props.desktopConn!} />
      </If>
      <If when={quitConfirmOpen()}>
        <QuitConfirmDialog
          runningCount={quitConfirmCount()}
          onMinimize={() => {
            quitConfirmOpen.set(false);
            try {
              Application.cancelQuitRequest();
            } catch {
              // Ignore.
            }
            hideToTray();
          }}
          onQuit={() => performQuit()}
          onCancel={() => {
            quitConfirmOpen.set(false);
            try {
              Application.cancelQuitRequest();
            } catch {
              // Ignore.
            }
          }}
        />
      </If>
      <WindowResizeEdges />
      <WindowControls />
      <Toaster />
    </View>
  );
}

export function createDesktopExtensionBindings(
  store: AgentStore,
  themeStore: ThemeStore,
): UiExtensionHostBindings {
  return {
    host: "desktop",
    locale: () => appLocale(),
    themeMode: () => themeStore.resolvedMode(),
    activeThemeId: () => themeStore.activeId(),
    currentSession: () => {
      const id = store.current();
      if (!id) return null;
      const meta = store.sessions().find((s) => s.id === id);
      return {
        id,
        title: meta?.title ?? "",
        cwd: meta?.cwd ?? store.cwd(),
        running: store.running()[id] ?? false,
        remoteDeviceId: meta?.remote_device_id ?? store.remoteDeviceId() ?? null,
      };
    },
    activeWorkspace: () => store.activeWorkspacePath() || store.cwd() || null,
    installedPlugins: () =>
      store.pluginPackages().map((pkg) => ({
        id: pkg.id,
        name: pkg.name,
        version: pkg.version,
        enabled: pkg.enabled,
      })),
    activeProvider: () => {
      const cfg = store.config();
      const providers = cfg?.providers ?? [];
      const current = store.configuration();
      const targetId = current.providerId ?? cfg?.default_provider ?? null;
      const matched =
        (targetId ? providers.find((p) => p.id === targetId && p.enabled) : null) ??
        providers.find((p) => p.enabled) ??
        null;
      if (!matched) return null;
      return {
        id: matched.id,
        name: matched.name,
        baseUrl: matched.base_url,
        billingMode: matched.billing?.mode ?? "api",
        planName: matched.billing?.plan_name ?? null,
        modelId: current.modelId ?? cfg?.default_model ?? null,
      };
    },
    sessionStats: () => ({
      totals: store.sessionTotals(),
      usage: store.currentUsage() ?? null,
      breakdown: store.currentBreakdown() ?? null,
    }),
    invokeBackend: <T = unknown>(pluginId: string, method: string, params?: unknown) =>
      store.invokePluginUi<T>(pluginId, method, params),
    openRightPanelTab: (tabId: string) => store.openExtensionTab(tabId),
    setDraft: (text: string) => store.draft.set(text),
    sendMessage: (text: string) => store.sendExtensionMessage(text),
    showNotice: (message: string, kind?: "info" | "success" | "error") => {
      notify(message, { kind: kind ?? "info" });
    },
  };
}

// Retain `nsh/base` and `nsh/base/plot` components in packaged desktop builds so
// signed UI extensions (such as `token-stats` and `a2ui`) can import them at runtime.
export const RETAINED_EXTENSION_RUNTIME_PARTS = {
  Canvas,
  Clipboard,
  Path2D,
  Plot,
  PlotAxis,
  Arc,
  Area,
  Bar,
  Dot,
  Grid,
  Line,
  Pie,
  Button,
  Checkbox,
  Collapsible,
  DatePicker,
  Dialog,
  DiffView,
  Editor,
  Input,
  Popover,
  Progress,
  Radio,
  RadioGroup,
  Select,
  Slider,
  Switch,
  Tab,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  Tabs,
  TextView,
  TimeField,
  Toast,
  ToastManager,
  ToastStack,
  Toggle,
  Tree,
  NshFlowController,
  NshFlowBackground,
  NshFlowControls,
  NshFlowHandle,
  NshFlowMiniMap,
  NshFlowView,
};

export function mountApp(selftest = false, selftestUntrusted = false): void {
  (globalThis as Record<string, unknown>).__pigUiRuntimeParts = RETAINED_EXTENSION_RUNTIME_PARTS;
  const themeStore = new ThemeStore();
  const store = new AgentStore(selftest, selftestUntrusted);
  const desktopConn = selftest ? undefined : new DesktopConnectionController(store);
  const uiExtensions = new UiExtensionRegistry("desktop");
  void uiExtensions.activate(createDesktopExtensionBindings(store, themeStore));
  mount(() => {
    currentWindow().set({
      title: "Pig Code",
      ...(!selftest ? { closeOnPress: false } : {}),
      ...(platform.os === "windows" ? { frame: "none" as const } : {}),
      titleBar: { style: "hidden" as const, height: TITLE_BAR_HEIGHT },
    });
    return (
      <App
        store={store}
        themeStore={themeStore}
        desktopConn={desktopConn}
        uiExtensions={uiExtensions}
        selftest={selftest}
      />
    );
  });
}
