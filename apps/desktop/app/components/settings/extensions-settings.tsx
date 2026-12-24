import { Scroll, signal, Text, token, View } from "nsh";
import { Button, Input, Switch, Tab, Tabs } from "nsh/base";
import { t } from "../../i18n";
import type { MessageKey } from "../../i18n";
import type { HookEntryConfig, HooksConfig } from "../../protocol";
import { ThemePicker } from "../../theme-picker";
import type { UiContext } from "../../ui-context";
import { Icon } from "../icon";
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

type HookEventKey =
  | "session_start"
  | "user_prompt_submit"
  | "pre_tool_use"
  | "permission_request"
  | "post_tool_use"
  | "post_tool_use_failure"
  | "stop";

const HOOK_EVENTS: {
  key: HookEventKey;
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

interface HookDraft {
  event: HookEventKey;
  editIndex: number | null;
  command: string;
  matcher: string;
  timeoutMs: string;
  background: boolean;
  enabled: boolean;
}

function HooksSettings(props: UiContext) {
  const config = () => props.store.config();
  const hooks = () => config()?.hooks;
  const enabled = () => Boolean(hooks()?.enabled);
  const entriesFor = (key: HookEventKey): HookEntryConfig[] => hooks()?.[key] ?? [];
  const totalCount = () => HOOK_EVENTS.reduce((sum, item) => sum + entriesFor(item.key).length, 0);
  const draft = signal<HookDraft | null>(null);

  const openAdd = (event: HookEventKey) => {
    draft.set({
      event,
      editIndex: null,
      command: "",
      matcher: "",
      timeoutMs: "",
      background: false,
      enabled: true,
    });
  };

  const openEdit = (event: HookEventKey, index: number, entry: HookEntryConfig) => {
    draft.set({
      event,
      editIndex: index,
      command: entry.command ?? "",
      matcher: entry.matcher ?? "",
      timeoutMs: entry.timeout_ms ? String(entry.timeout_ms) : "",
      background: Boolean(entry.background),
      enabled: entry.enabled !== false,
    });
  };

  const updateEventList = (event: HookEventKey, nextList: HookEntryConfig[]) => {
    props.store.saveHooksOptions({ [event]: nextList } as Partial<HooksConfig>);
  };

  const saveDraft = () => {
    const current = draft();
    if (!current) return;
    const command = current.command.trim();
    if (!command) return;
    const parsedTimeout = current.timeoutMs.trim() ? Number(current.timeoutMs.trim()) : null;
    const entry: HookEntryConfig = {
      command,
      ...(current.matcher.trim() ? { matcher: current.matcher.trim() } : {}),
      ...(parsedTimeout && Number.isFinite(parsedTimeout) && parsedTimeout > 0
        ? { timeout_ms: Math.round(parsedTimeout) }
        : {}),
      ...(current.background ? { background: true } : {}),
      ...(current.enabled === false ? { enabled: false } : {}),
    };
    const list = [...entriesFor(current.event)];
    if (current.editIndex !== null && current.editIndex >= 0 && current.editIndex < list.length) {
      list[current.editIndex] = entry;
    } else {
      list.push(entry);
    }
    updateEventList(current.event, list);
    draft.set(null);
  };

  const toggleEntryEnabled = (event: HookEventKey, index: number, nextEnabled: boolean) => {
    const list = [...entriesFor(event)];
    const existing = list[index];
    if (!existing) return;
    list[index] = { ...existing, enabled: nextEnabled };
    updateEventList(event, list);
  };

  const deleteEntry = (event: HookEventKey, index: number) => {
    const list = entriesFor(event).filter((_, i) => i !== index);
    updateEventList(event, list);
    const current = draft();
    if (current && current.event === event && current.editIndex === index) {
      draft.set(null);
    }
  };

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
                  const isEditingThis = () => draft()?.event === ev().key;
                  return (
                    <View
                      testID={`hooks-event-${ev().key}`}
                      class="gap-2 border-b border-border px-4 py-3 last:border-b-0"
                    >
                      <View class="flex-row items-center justify-between gap-2">
                        <View class="min-w-0 flex-1 flex-row items-center gap-2">
                          <Text class="text-sm font-medium text-foreground">{t(ev().labelKey)}</Text>
                          <Text class="rounded-full bg-muted px-2 py-0.5 font-mono text-[11px] text-muted-foreground">
                            {list().length}
                          </Text>
                        </View>
                        <Button
                          testID={`hooks-add-${ev().key}`}
                          disabled={!config()}
                          class="flex-row items-center gap-1 rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent disabled:opacity-40"
                          onPress={() => openAdd(ev().key)}
                        >
                          <Icon name="plus" size={12} color={token("foreground")} />
                          <Text class="text-xs text-foreground">{t("settings.hooks.add")}</Text>
                        </Button>
                      </View>
                      <If when={list().length > 0}>
                        <View class="gap-1.5">
                          <Each of={list()} key={(_, index) => `${ev().key}:${index}`}>
                            {(entry, index) => {
                              const isEnabled = () => entry().enabled !== false;
                              return (
                                <View
                                  testID={`hook-row-${ev().key}-${index()}`}
                                  class={`flex-row items-center gap-2 rounded-lg border border-border/70 bg-muted/20 px-3 py-2 ${isEnabled() ? "" : "opacity-60"}`}
                                >
                                  <View class="min-w-0 flex-1 gap-0.5">
                                    <View class="flex-row items-center gap-1.5">
                                      <If when={Boolean(entry().matcher)}>
                                        <View class="rounded bg-primary/15 px-1.5 py-0.5">
                                          <Text class="font-mono text-[10px]" style={{ color: token("primary") }}>
                                            {entry().matcher}
                                          </Text>
                                        </View>
                                      </If>
                                      <If when={Boolean(entry().background)}>
                                        <View class="rounded bg-muted px-1.5 py-0.5">
                                          <Text class="text-[10px] text-muted-foreground">
                                            {t("settings.hooks.background_badge")}
                                          </Text>
                                        </View>
                                      </If>
                                      <If when={!isEnabled()}>
                                        <View class="rounded bg-muted px-1.5 py-0.5">
                                          <Text class="text-[10px] text-muted-foreground">
                                            {t("settings.hooks.disabled_badge")}
                                          </Text>
                                        </View>
                                      </If>
                                      <Text
                                        style={{ numberOfLines: 1, userSelect: "text" }}
                                        class="min-w-0 flex-1 font-mono text-xs text-foreground"
                                      >
                                        {entry().command ?? ""}
                                      </Text>
                                    </View>
                                  </View>
                                  <Switch
                                    testID={`hook-toggle-${ev().key}-${index()}`}
                                    checked={isEnabled()}
                                    accessibilityLabel={t("settings.hooks.enabled_label")}
                                    onChange={({ checked }) => toggleEntryEnabled(ev().key, index(), checked)}
                                    trackClass="h-4 w-7 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                                    thumbClass="h-3 w-3 rounded-full bg-background shadow-sm transition-transform checked:translate-x-3"
                                  />
                                  <Button
                                    testID={`hook-edit-${ev().key}-${index()}`}
                                    class="rounded-(--radius) px-2 py-1 hover:bg-accent"
                                    onPress={() => openEdit(ev().key, index(), entry())}
                                  >
                                    <Text class="text-xs text-muted-foreground">{t("settings.hooks.edit")}</Text>
                                  </Button>
                                  <Button
                                    testID={`hook-delete-${ev().key}-${index()}`}
                                    class="rounded-(--radius) px-2 py-1 hover:bg-destructive/10"
                                    onPress={() => deleteEntry(ev().key, index())}
                                  >
                                    <Text class="text-xs text-destructive">{t("settings.hooks.delete")}</Text>
                                  </Button>
                                </View>
                              );
                            }}
                          </Each>
                        </View>
                      </If>
                      <If when={isEditingThis() && Boolean(draft())}>
                        <View
                          testID={`hooks-editor-${ev().key}`}
                          class="gap-2.5 rounded-lg border border-primary/40 bg-card p-3"
                        >
                          <View class="gap-1">
                            <Text class="text-xs font-medium text-muted-foreground">
                              {t("settings.hooks.command_label")}
                            </Text>
                            <Input
                              testID={`hooks-command-input-${ev().key}`}
                              value={draft()!.command}
                              placeholder={t("settings.hooks.command_placeholder")}
                              onChange={({ value }) =>
                                draft.update((cur) => (cur ? { ...cur, command: value } : cur))
                              }
                              onSubmit={saveDraft}
                              class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                            />
                          </View>
                          <View class="flex-row gap-2.5">
                            <View class="min-w-0 flex-1 gap-1">
                              <Text class="text-xs font-medium text-muted-foreground">
                                {t("settings.hooks.matcher_label")}
                              </Text>
                              <Input
                                testID={`hooks-matcher-input-${ev().key}`}
                                value={draft()!.matcher}
                                placeholder={t("settings.hooks.matcher_placeholder")}
                                onChange={({ value }) =>
                                  draft.update((cur) => (cur ? { ...cur, matcher: value } : cur))
                                }
                                class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                              />
                            </View>
                            <View class="w-36 gap-1">
                              <Text class="text-xs font-medium text-muted-foreground">
                                {t("settings.hooks.timeout_label")}
                              </Text>
                              <Input
                                testID={`hooks-timeout-input-${ev().key}`}
                                value={draft()!.timeoutMs}
                                placeholder={t("settings.hooks.timeout_placeholder")}
                                onChange={({ value }) =>
                                  draft.update((cur) => (cur ? { ...cur, timeoutMs: value } : cur))
                                }
                                class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                              />
                            </View>
                          </View>
                          <View class="flex-row items-center justify-between gap-3">
                            <View class="flex-row items-center gap-2">
                              <Switch
                                testID={`hooks-bg-toggle-${ev().key}`}
                                checked={draft()!.background}
                                accessibilityLabel={t("settings.hooks.background_label")}
                                onChange={({ checked }) =>
                                  draft.update((cur) => (cur ? { ...cur, background: checked } : cur))
                                }
                                trackClass="h-4 w-7 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                                thumbClass="h-3 w-3 rounded-full bg-background shadow-sm transition-transform checked:translate-x-3"
                              />
                              <Text class="text-xs text-muted-foreground">
                                {t("settings.hooks.background_label")}
                              </Text>
                            </View>
                            <View class="flex-row items-center gap-2">
                              <Button
                                testID={`hooks-cancel-${ev().key}`}
                                class="rounded-(--radius) px-2.5 py-1 hover:bg-muted"
                                onPress={() => draft.set(null)}
                              >
                                <Text class="text-xs text-muted-foreground">{t("settings.hooks.cancel")}</Text>
                              </Button>
                              <Button
                                testID={`hooks-save-${ev().key}`}
                                disabled={!draft()!.command.trim()}
                                class="rounded-(--radius) bg-primary px-3 py-1 disabled:opacity-40"
                                onPress={saveDraft}
                              >
                                <Text class="text-xs text-primary-foreground">{t("settings.hooks.save")}</Text>
                              </Button>
                            </View>
                          </View>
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
    onUpdateBackendPlugin: (plugin: Parameters<UiContext["store"]["updateBackendPluginFromMarketplace"]>[0]) =>
      props.store.updateBackendPluginFromMarketplace(plugin),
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
