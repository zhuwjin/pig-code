import { effect, View } from "nsh";
import type { MessageKey } from "../../i18n";
import type { UiContext } from "../../ui-context";
import type { IconName } from "../icon";
import { DaemonRequiredGate } from "../daemon-required-overlay";
import { ThemePicker } from "../../theme-picker";
import { ArchivedSettings } from "./archived-settings";
import { BotSettings } from "./bot-settings";
import { ExtensionsSettings, type ExtensionsTabId } from "./extensions-settings";
import { GeneralSettings } from "./general-settings";
import { HostsSettings, type HostsTabId } from "./hosts-settings";
import { ModelSettings } from "./model-settings";
import { SecuritySettings, type SecurityTabId } from "./security-settings";
import type { SettingsFocusRequest } from "./settings-search";
import { ShortcutsSettings } from "./shortcuts-settings";
import { SubagentsSettings } from "./subagents-settings";
import { ToolsSettings } from "./tools-settings";
import { UsageSettings, type UsageBreakdownTab } from "./usage-settings";

export type { ExtensionsTabId } from "./extensions-settings";
export type { HostsTabId } from "./hosts-settings";
export type { SecurityTabId } from "./security-settings";
export type { UsageBreakdownTab } from "./usage-settings";

export type SettingsPageId =
  | "general"
  | "appearance"
  | "shortcuts"
  | "archived"
  | "models"
  | "usage"
  | "tools"
  | "bots"
  | "subagents"
  | "extensions"
  | "security"
  | "hosts";

export interface SettingsTarget {
  page: SettingsPageId;
  extensionsTab?: ExtensionsTabId;
  hostsTab?: HostsTabId;
  securityTab?: SecurityTabId;
  usageTab?: UsageBreakdownTab;
  usageSessionId?: string | null;
}

export interface SettingsNavItem {
  id: SettingsPageId;
  titleKey: MessageKey;
  icon: IconName;
}

export interface SettingsNavGroup {
  id: "general" | "ai" | "security";
  titleKey: MessageKey;
  items: SettingsNavItem[];
}

export const SETTINGS_GROUPS: SettingsNavGroup[] = [
  {
    id: "general",
    titleKey: "settings.nav.group.general",
    items: [
      { id: "general", titleKey: "settings.nav.general", icon: "settings" },
      { id: "appearance", titleKey: "settings.nav.appearance", icon: "palette" },
      { id: "shortcuts", titleKey: "settings.nav.shortcuts", icon: "keyboard" },
      { id: "archived", titleKey: "settings.nav.archived", icon: "archive" },
    ],
  },
  {
    id: "ai",
    titleKey: "settings.nav.group.ai",
    items: [
      { id: "models", titleKey: "settings.nav.models", icon: "cpu" },
      { id: "usage", titleKey: "settings.nav.usage", icon: "activity" },
      { id: "tools", titleKey: "settings.nav.tools", icon: "terminal" },
      { id: "bots", titleKey: "settings.nav.bots", icon: "bot" },
      { id: "subagents", titleKey: "settings.nav.subagents", icon: "waypoints" },
      { id: "extensions", titleKey: "settings.nav.extensions", icon: "sliders-horizontal" },
    ],
  },
  {
    id: "security",
    titleKey: "settings.nav.group.security",
    items: [
      { id: "security", titleKey: "settings.nav.security", icon: "shield-check" },
      { id: "hosts", titleKey: "settings.nav.hosts", icon: "server" },
    ],
  },
];

export const SETTINGS_PAGES: SettingsNavItem[] = SETTINGS_GROUPS.flatMap((group) => group.items);

export function settingsPageRequiresDaemon(page: SettingsPageId, hostsTab: HostsTabId = "devices"): boolean {
  switch (page) {
    case "general":
    case "appearance":
    case "shortcuts":
      return false;
    case "hosts":
      return hostsTab !== "sync";
    default:
      return true;
  }
}

export function resolveSettingsTarget(raw: string): SettingsTarget | null {
  switch (raw) {
    case "general":
      return { page: "general" };
    case "appearance":
      return { page: "appearance" };
    case "shortcuts":
      return { page: "shortcuts" };
    case "archived":
      return { page: "archived" };
    case "models":
      return { page: "models" };
    case "usage":
      return { page: "usage" };
    case "usage_logs":
      return { page: "usage", usageTab: "logs" };
    case "tools":
    case "developer":
      return { page: "tools" };
    case "security":
      return { page: "security" };
    case "security_rules":
      return { page: "security", securityTab: "rules" };
    case "extensions":
      return { page: "extensions" };
    case "mcp":
      return { page: "extensions", extensionsTab: "mcp" };
    case "skills":
      return { page: "extensions", extensionsTab: "skills" };
    case "hooks":
      return { page: "extensions", extensionsTab: "hooks" };
    case "plugins":
      return { page: "extensions", extensionsTab: "plugins" };
    case "marketplace":
      return { page: "extensions", extensionsTab: "marketplace" };
    case "bots":
      return { page: "bots" };
    case "subagents":
    case "agents":
      return { page: "subagents" };
    case "hosts":
      return { page: "hosts" };
    case "remote_devices":
      return { page: "hosts", hostsTab: "devices" };
    case "remote":
      return { page: "hosts", hostsTab: "sync" };
    default:
      return null;
  }
}

export function SettingsPage(props: UiContext & {
  page: SettingsPageId;
  extensionsTab: ExtensionsTabId;
  hostsTab: HostsTabId;
  securityTab?: SecurityTabId;
  usageTab?: UsageBreakdownTab;
  usageSessionId?: string | null;
  usageNavNonce?: number;
  diagnosticsOpenNonce?: number;
  settingsFocus?: SettingsFocusRequest | null;
  onSelectExtensionsTab: (tab: ExtensionsTabId) => void;
  onSelectHostsTab: (tab: HostsTabId) => void;
  onSelectSecurityTab?: (tab: SecurityTabId) => void;
  onOpenLocalDaemonSettings?: () => void;
  onCloseSettings?: () => void;
}) {
  effect(() => {
    void props.page;
    void props.extensionsTab;
    void props.hostsTab;
    void props.securityTab;
    queueMicrotask(() => {
      if (props.store.globalError()) props.store.globalError.set("");
      if (props.store.relayError()) props.store.relayError.set("");
      if (props.store.remoteDevicesError()) props.store.remoteDevicesError.set("");
    });
  });
  const appearancePickerProps = () => ({
    section: "appearance" as const,
    store: props.themeStore,
    packages: () => props.store.pluginPackages(),
    runtime: () => props.store.pluginRuntime(),
    logs: () => props.store.pluginLogs(),
    onRetryPackage: (plugin: Parameters<UiContext["store"]["retryPlugin"]>[0]) => props.store.retryPlugin(plugin),
    error: () => props.store.themeError(),
    onDismissError: () => props.store.themeError.set(""),
    onChange: () => props.store.saveThemePreference(props.themeStore.activeId(), props.themeStore.mode()),
    heroEffect: () => props.store.heroEffect(),
    onHeroEffectChange: (effect: Parameters<UiContext["store"]["saveHeroEffect"]>[0]) => props.store.saveHeroEffect(effect),
    onLanguageChange: (language: Parameters<UiContext["store"]["saveLanguage"]>[0]) => props.store.saveLanguage(language),
    onTogglePackage: (plugin: Parameters<UiContext["store"]["setPluginEnabled"]>[0]) => {
      const current = props.store.pluginPackages().find((item) => item.id === plugin.id) ?? plugin;
      props.store.setPluginEnabled(current, !current.enabled);
    },
    onRefreshPackages: () => props.store.syncPlugins(),
    onInstallPlugin: (packagePath: string, rootPath: string) => props.store.installPlugin(packagePath, rootPath),
    onUninstallPlugin: (plugin: Parameters<UiContext["store"]["uninstallPlugin"]>[0]) => props.store.uninstallPlugin(plugin),
    uiExtensions: props.uiExtensions,
    focus: () => props.settingsFocus ?? null,
  });

  return (
    <View testID="settings-page" class={props.themeStore.classes("settings.root", "min-w-0 flex-1 bg-background")}>
      <DaemonRequiredGate
        store={props.store}
        themeStore={props.themeStore}
        desktopConn={props.desktopConn}
        required={props.page !== "hosts" && settingsPageRequiresDaemon(props.page, props.hostsTab)}
        onOpenLocalDaemonSettings={props.onOpenLocalDaemonSettings}
      >
        <View class="min-w-0 flex-1">
          <If when={props.page === "general"}>
            <GeneralSettings
              {...props}
              diagnosticsOpenNonce={props.diagnosticsOpenNonce}
              focus={() => props.settingsFocus ?? null}
            />
          </If>
          <If when={props.page === "appearance"}><ThemePicker {...appearancePickerProps()} /></If>
          <If when={props.page === "shortcuts"}><ShortcutsSettings /></If>
          <If when={props.page === "archived"}>
            <ArchivedSettings {...props} onCloseSettings={props.onCloseSettings} />
          </If>
          <If when={props.page === "models"}><ModelSettings {...props} /></If>
          <If when={props.page === "usage"}>
            <UsageSettings
              {...props}
              initialTab={props.usageTab}
              initialSessionId={props.usageSessionId}
              navNonce={props.usageNavNonce}
            />
          </If>
          <If when={props.page === "tools"}>
            <ToolsSettings {...props} focus={() => props.settingsFocus ?? null} />
          </If>
          <If when={props.page === "bots"}><BotSettings {...props} onCloseSettings={props.onCloseSettings} /></If>
          <If when={props.page === "subagents"}><SubagentsSettings {...props} /></If>
          <If when={props.page === "extensions"}>
            <ExtensionsSettings
              {...props}
              tab={props.extensionsTab}
              onSelectTab={props.onSelectExtensionsTab}
            />
          </If>
          <If when={props.page === "security"}>
            <SecuritySettings
              {...props}
              tab={props.securityTab}
              focus={() => props.settingsFocus ?? null}
              onSelectTab={props.onSelectSecurityTab}
            />
          </If>
          <If when={props.page === "hosts"}>
            <HostsSettings
              {...props}
              tab={props.hostsTab}
              onSelectTab={props.onSelectHostsTab}
              onOpenLocalDaemonSettings={props.onOpenLocalDaemonSettings}
            />
          </If>
        </View>
      </DaemonRequiredGate>
    </View>
  );
}
