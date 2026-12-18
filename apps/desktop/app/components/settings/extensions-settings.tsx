import { Scroll, Text, View } from "nsh";
import { Switch, Tab, Tabs } from "nsh/base";
import { t } from "../../i18n";
import type { MessageKey } from "../../i18n";
import type { HookEntryConfig } from "../../protocol";
import { ThemePicker } from "../../theme-picker";
import type { UiContext } from "../../ui-context";
import { PluginMarketplace } from "./marketplace";
import { McpSettings } from "./mcp-settings";
import { SkillsSettings } from "./skills-settings";

export type ExtensionsTabId = "mcp" | "skills" | "hooks" | "plugins" | "marketplace";

const EXTENSION_TABS: { id: ExtensionsTabId; labelKey: MessageKey }[] = [
  { id: "mcp", labelKey: "settings.extensions.tab.mcp" },
  { id: "skills", labelKey: "settings.extensions.tab.skills" },
  { id: "hooks", labelKey: "settings.extensions.tab.hooks" },
  { id: "plugins", labelKey: "settings.extensions.tab.plugins" },
  { id: "marketplace", labelKey: "settings.extensions.tab.marketplace" },
];

const HOOK_EVENTS: {
  key: "session_start" | "user_prompt_submit" | "pre_tool_use" | "permission_request" | "post_tool_use" | "post_tool_use_failure" | "stop";
  labelKey: MessageKey;
}[] = [
  { key: "session_start", labelKey: "settings.hooks.event.session_start" },
  { key: "user_prompt_submit", labelKey: "settings.hooks.event.user_prompt_submit" },
  { key: "pre_tool_use", labelKey: "settings.hooks.event.pre_tool_use" },
  { key: "permission_request", labelKey: "settings.hooks.event.permission_request" },
  { key: "post_tool_use", labelKey: "settings.hooks.event.post_tool_use" },
  { key: "post_tool_use_failure", labelKey: "settings.hooks.event.post_tool_use_failure" },
  { key: "stop", labelKey: "settings.hooks.event.stop" },
];

function HooksSettings(props: UiContext) {
  const config = () => props.store.config();
  const hooks = () => config()?.hooks;
  const enabled = () => Boolean(hooks()?.enabled);
  const entriesFor = (key: (typeof HOOK_EVENTS)[number]["key"]): HookEntryConfig[] =>
    hooks()?.[key] ?? [];
  const totalCount = () => HOOK_EVENTS.reduce((sum, item) => sum + entriesFor(item.key).length, 0);

  return (
    <View testID="hooks-settings" class="min-h-0 flex-1 bg-background">
      <Scroll class="flex-1">
        <View class="w-full max-w-[960px] gap-5 p-6">
          <View class="gap-1 border-b border-border pb-4">
            <Text class="text-lg font-semibold text-foreground">{t("settings.hooks.title")}</Text>
            <Text class="text-xs leading-5 text-muted-foreground">{t("settings.hooks.description")}</Text>
          </View>
          <View class="rounded-xl border border-border">
            <View class="flex-row items-center gap-4 p-4">
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-sm font-medium text-foreground">{t("settings.hooks.enable.label")}</Text>
                <Text class="text-xs text-muted-foreground">{t("settings.hooks.enable.description")}</Text>
              </View>
              <Switch
                testID="hooks-enabled-toggle"
                checked={enabled()}
                disabled={!config()}
                accessibilityLabel={t("settings.hooks.enable.label")}
                onChange={({ checked }) => props.store.saveHooksOptions({ enabled: checked })}
                trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary disabled:opacity-40"
                thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
              />
            </View>
          </View>
          <View class="gap-2">
            <View class="flex-row items-center justify-between">
              <Text class="text-xs font-medium text-muted-foreground">{t("settings.hooks.configured.title")}</Text>
              <Text class="font-mono text-xs text-muted-foreground">
                {t("settings.hooks.configured.total", { count: String(totalCount()) })}
              </Text>
            </View>
            <View class="rounded-xl border border-border">
              <Each of={HOOK_EVENTS} key={(ev) => ev.key}>
                {(ev) => {
                  const list = () => entriesFor(ev().key);
                  return (
                    <View class="gap-1.5 border-b border-border px-4 py-3 last:border-b-0">
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="text-sm font-medium text-foreground">{t(ev().labelKey)}</Text>
                        <Text class="rounded-full bg-muted px-2 py-0.5 font-mono text-[11px] text-muted-foreground">
                          {list().length}
                        </Text>
                      </View>
                      <If when={list().length > 0}>
                        <View class="gap-1 pt-1">
                          <Each of={list()} key="index">
                            {(entry) => (
                              <Text style={{ numberOfLines: 1, userSelect: "text" }} class="font-mono text-xs text-muted-foreground">
                                {entry().matcher ? `[${entry().matcher}] ` : ""}{entry().command ?? ""}
                              </Text>
                            )}
                          </Each>
                        </View>
                      </If>
                    </View>
                  );
                }}
              </Each>
            </View>
            <Text class="text-xs text-muted-foreground">{t("settings.hooks.config_hint")}</Text>
          </View>
        </View>
      </Scroll>
    </View>
  );
}

export function ExtensionsSettings(props: UiContext & {
  tab: ExtensionsTabId;
  onSelectTab: (tab: ExtensionsTabId) => void;
}) {
  const pluginPickerProps = () => ({
    section: "plugins" as const,
    store: props.themeStore,
    packages: () => props.store.pluginPackages(),
    fontFamilies: () => props.store.fontFamilies(),
    runtime: () => props.store.pluginRuntime(),
    logs: () => props.store.pluginLogs(),
    onRetryPackage: (plugin: Parameters<UiContext["store"]["retryPlugin"]>[0]) => props.store.retryPlugin(plugin),
    error: () => props.store.globalError() || props.store.themeError(),
    onDismissError: () => {
      props.store.globalError.set("");
      props.store.themeError.set("");
    },
    onChange: () => props.store.saveThemePreference(props.themeStore.activeId(), props.themeStore.mode()),
    heroEffect: () => props.store.heroEffect(),
    onHeroEffectChange: (effect: Parameters<UiContext["store"]["saveHeroEffect"]>[0]) => props.store.saveHeroEffect(effect),
    onLanguageChange: (language: Parameters<UiContext["store"]["saveLanguage"]>[0]) => props.store.saveLanguage(language),
    onFontsChange: (ui: string, mono: string) => props.store.saveFonts(ui, mono),
    onTogglePackage: (plugin: Parameters<UiContext["store"]["setPluginEnabled"]>[0]) => {
      const current = props.store.pluginPackages().find((item) => item.id === plugin.id) ?? plugin;
      props.store.setPluginEnabled(current, !current.enabled);
    },
    onRefreshPackages: () => props.store.syncPlugins(),
    onInstallPlugin: (
      packagePath: string,
      rootPath: string,
      options?: Parameters<UiContext["store"]["installPlugin"]>[2],
    ) => props.store.installPlugin(packagePath, rootPath, options),
    onUninstallPlugin: (plugin: Parameters<UiContext["store"]["uninstallPlugin"]>[0]) => props.store.uninstallPlugin(plugin),
    conflicts: () => props.store.pluginConflicts(),
    readPluginConfig: (
      plugin: Parameters<UiContext["store"]["readPluginConfig"]>[0],
      key: string,
      sessionId?: string | null,
    ) => props.store.readPluginConfig(plugin, key, sessionId),
    writePluginConfig: (
      plugin: Parameters<UiContext["store"]["writePluginConfig"]>[0],
      key: string,
      value: unknown,
      sessionId?: string | null,
    ) => props.store.writePluginConfig(plugin, key, value, sessionId),
    currentSessionId: () => props.store.current(),
    setPluginSecret: (
      plugin: Parameters<UiContext["store"]["setPluginSecret"]>[0],
      credential: string,
      secret: string,
    ) => props.store.setPluginSecret(plugin, credential, secret),
    clearPluginSecret: (
      plugin: Parameters<UiContext["store"]["clearPluginSecret"]>[0],
      credential: string,
    ) => props.store.clearPluginSecret(plugin, credential),
    uiExtensions: props.uiExtensions,
  });

  return (
    <View testID="extensions-settings" class="min-h-0 flex-1 bg-background">
      <View class="border-b border-border px-6 pt-4">
        <Tabs class="flex-row items-center gap-1">
          <Each of={EXTENSION_TABS} key={(item) => item.id}>
            {(item) => {
              const selected = () => props.tab === item().id;
              return (
                <Tab
                  testID={`extensions-tab-${item().id}`}
                  selected={selected()}
                  class={`border-b-2 px-3 pb-2.5 pt-1 ${selected() ? "border-primary" : "border-transparent hover:border-border"}`}
                  onPress={() => props.onSelectTab(item().id)}
                >
                  <Text class={selected() ? "text-sm text-foreground" : "text-sm text-muted-foreground"}>
                    {t(item().labelKey)}
                  </Text>
                </Tab>
              );
            }}
          </Each>
        </Tabs>
      </View>
      <View class="min-h-0 flex-1">
        <If when={props.tab === "mcp"}><McpSettings {...props} /></If>
        <If when={props.tab === "skills"}><SkillsSettings {...props} /></If>
        <If when={props.tab === "hooks"}><HooksSettings {...props} /></If>
        <If when={props.tab === "plugins"}><ThemePicker {...pluginPickerProps()} /></If>
        <If when={props.tab === "marketplace"}><PluginMarketplace {...props} /></If>
      </View>
    </View>
  );
}
