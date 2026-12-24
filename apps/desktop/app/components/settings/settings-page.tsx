import { effect, View } from "nsh";
import type { MessageKey } from "../../i18n";
import type { UiContext } from "../../ui-context";
import type { IconName } from "../icon";
import { ThemePicker } from "../../theme-picker";
import { BotSettings } from "./bot-settings";
import { ExtensionsSettings, type ExtensionsTabId } from "./extensions-settings";
import { HostsSettings, type HostsTabId } from "./hosts-settings";
import { ModelSettings } from "./model-settings";
import { SecuritySettings } from "./security-settings";
import { UsageSettings, type UsageBreakdownTab } from "./usage-settings";

export type { ExtensionsTabId } from "./extensions-settings";
export type { HostsTabId } from "./hosts-settings";
export type { UsageBreakdownTab } from "./usage-settings";

export type SettingsPageId =
  | "models"
  | "usage"
  | "security"
  | "extensions"
  | "bots"
  | "hosts"
  | "appearance";

export interface SettingsTarget {
  page: SettingsPageId;
  extensionsTab?: ExtensionsTabId;
  hostsTab?: HostsTabId;
  usageTab?: UsageBreakdownTab;
  usageSessionId?: string | null;
}

export const SETTINGS_PAGES: { id: SettingsPageId; titleKey: MessageKey; icon: IconName }[] = [
  { id: "models", titleKey: "settings.nav.models", icon: "settings" },
  { id: "usage", titleKey: "settings.nav.usage", icon: "activity" },
  { id: "security", titleKey: "settings.nav.security", icon: "shield-check" },
  { id: "extensions", titleKey: "settings.nav.extensions", icon: "sliders-horizontal" },
  { id: "bots", titleKey: "settings.nav.bots", icon: "bot" },
  { id: "hosts", titleKey: "settings.nav.hosts", icon: "server" },
  { id: "appearance", titleKey: "settings.nav.appearance", icon: "sun" },
];

export function resolveSettingsTarget(raw: string): SettingsTarget | null {
  switch (raw) {
    case "models":
      return { page: "models" };
    case "usage":
      return { page: "usage" };
    case "usage_logs":
      return { page: "usage", usageTab: "logs" };
    case "security":
    case "developer":
      return { page: "security" };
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
    case "hosts":
      return { page: "hosts" };
    case "remote_devices":
      return { page: "hosts", hostsTab: "devices" };
    case "remote":
      return { page: "hosts", hostsTab: "sync" };
    case "appearance":
      return { page: "appearance" };
    default:
      return null;
  }
}

export function SettingsPage(props: UiContext & {
  page: SettingsPageId;
  extensionsTab: ExtensionsTabId;
  hostsTab: HostsTabId;
  usageTab?: UsageBreakdownTab;
  usageSessionId?: string | null;
  usageNavNonce?: number;
  onSelectExtensionsTab: (tab: ExtensionsTabId) => void;
  onSelectHostsTab: (tab: HostsTabId) => void;
  onCloseSettings?: () => void;
}) {
  effect(() => {
    void props.page;
    void props.extensionsTab;
    void props.hostsTab;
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
    showFps: () => props.store.config()?.developer?.show_fps ?? false,
    onShowFpsChange: (checked: boolean) => props.store.saveDeveloperOptions({ show_fps: checked }),
    uiExtensions: props.uiExtensions,
  });

  return (
    <View testID="settings-page" class={props.themeStore.classes("settings.root", "min-w-0 flex-1 bg-background")}>
      <View class="min-w-0 flex-1">
        <If when={props.page === "models"}><ModelSettings {...props} /></If>
        <If when={props.page === "usage"}>
          <UsageSettings
            {...props}
            initialTab={props.usageTab}
            initialSessionId={props.usageSessionId}
            navNonce={props.usageNavNonce}
          />
        </If>
        <If when={props.page === "security"}><SecuritySettings {...props} /></If>
        <If when={props.page === "extensions"}>
          <ExtensionsSettings
            {...props}
            tab={props.extensionsTab}
            onSelectTab={props.onSelectExtensionsTab}
          />
        </If>
        <If when={props.page === "bots"}><BotSettings {...props} onCloseSettings={props.onCloseSettings} /></If>
        <If when={props.page === "hosts"}>
          <HostsSettings
            {...props}
            tab={props.hostsTab}
            onSelectTab={props.onSelectHostsTab}
          />
        </If>
        <If when={props.page === "appearance"}><ThemePicker {...appearancePickerProps()} /></If>
      </View>
    </View>
  );
}
