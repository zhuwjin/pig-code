import { Buffer } from "buffer";
import { colorScheme, computed, Picker, platform, Scroll, Text, token, View, signal } from "nsh";
import { Button, Collapsible, Dialog, Input, Select, Switch } from "nsh/base";
import { Application } from "nsh/desktop";
import { errorMessage, HeroEffectId, PluginConfigItem, PluginContributionConflict, PluginPackageInfo, PluginRuntimeState, PluginUiExtensionTarget } from "./protocol";
import { ActiveBorderBeam, ActivityOrb } from "./components/activity-orb";
import { ExtensionBoundary } from "./components/extension-boundary";
import { Icon } from "./components/icon";
import { HERO_EFFECT_OPTIONS, HeroWordmark } from "./components/wordmark";
import { PluginConfigEditor, PluginCredentialEditor } from "./components/plugin-config-editor";
import { ShortcutsSettingsSection } from "./components/shortcuts-ui";
import { appLocale, languagePreference, setLanguagePreference, t } from "./i18n";
import type { LanguagePreference, MessageKey } from "./i18n";
import { FONT_SCALE_PRESETS, ThemeStore } from "./theme";
import {
  BORDER_BEAM_OPTIONS,
  ORB_PREFERENCE_OPTIONS,
  type BorderBeamPreference,
  type OrbPreference,
  type OrbVariant,
  type TurnFoldMode,
} from "./conversation";
import { DEFAULT_THEME_ID, ThemeDefinition, ThemeMode, themePreviewColor } from "./themes";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE, POPUP_MOTION_CLASS, popupGlassProps } from "./ui/glass";
import { pluginInstance } from "./plugins/runtime";
import type { UiExtensionRegistry, UiInstalledExtension } from "../../../packages/client-core/plugins/ui-extensions";
import { resolveLocalizedLabel } from "../../../sdk/pig-ui-plugin/index";

const MODE_OPTIONS: { value: ThemeMode; label: MessageKey }[] = [
  { value: "light", label: "settings.appearance.mode.light" },
  { value: "dark", label: "settings.appearance.mode.dark" },
  { value: "system", label: "settings.appearance.mode.system" },
];

type ThemeFilter = "all" | "light" | "dark";

const THEME_FILTERS: { value: ThemeFilter; label: MessageKey }[] = [
  { value: "all", label: "settings.appearance.filter.all" },
  { value: "light", label: "settings.appearance.filter.light" },
  { value: "dark", label: "settings.appearance.filter.dark" },
];

const TURN_FOLD_OPTIONS: { value: TurnFoldMode; labelKey: MessageKey }[] = [
  { value: "compact", labelKey: "settings.appearance.display.turn_fold_compact" },
  { value: "timeline", labelKey: "settings.appearance.display.turn_fold_timeline" },
];

const AUTO_PREVIEW_ORBS: readonly OrbVariant[] = ["solving", "searching", "working", "composing"];

function orbLabelKey(pref: OrbPreference): MessageKey {
  return `settings.appearance.activity_motion.orb.${pref}` as MessageKey;
}

function beamLabelKey(pref: BorderBeamPreference): MessageKey {
  return `settings.appearance.activity_motion.beam.${pref}` as MessageKey;
}

const LANGUAGE_OPTIONS: { value: LanguagePreference; labelKey: MessageKey }[] = [
  { value: "system", labelKey: "settings.appearance.language.system" },
  { value: "zh-CN", labelKey: "settings.appearance.language.zh_cn" },
  { value: "en", labelKey: "settings.appearance.language.en" },
];

function languageLabel(value: LanguagePreference): string {
  const option = LANGUAGE_OPTIONS.find((item) => item.value === value);
  return t(option?.labelKey ?? "settings.appearance.language.system");
}

function themeModeOf(theme: ThemeDefinition): "light" | "dark" {
  return theme.mode ?? (colorScheme() === "dark" ? "dark" : "light");
}

function MiniWindow(props: { dark: boolean }) {
  const wallpaper = props.dark ? "#26262b" : "#dfe4ec";
  const window = props.dark ? "#1b1b1e" : "#ffffff";
  const bar = props.dark ? "#3a3a42" : "#ccd2db";
  return (
    <View class="h-[60px] w-[100px] shrink-0 p-[7px]" style={{ backgroundColor: wallpaper }}>
      <View class="h-full w-full overflow-hidden rounded-[4px]" style={{ backgroundColor: window }}>
        <View class="h-[11px] w-full flex-row items-center gap-[2px] px-1" style={{ backgroundColor: bar }}>
          <View class="h-[3px] w-[3px] rounded-full" style={{ backgroundColor: "#ff5f57" }} />
          <View class="h-[3px] w-[3px] rounded-full" style={{ backgroundColor: "#febc2e" }} />
          <View class="h-[3px] w-[3px] rounded-full" style={{ backgroundColor: "#28c840" }} />
        </View>
        <View class="gap-[3px] p-[5px]">
          <View class="h-[3px] w-[30px] rounded-full" style={{ backgroundColor: "#3b82f6" }} />
          <View class="h-[3px] w-[54px] rounded-full" style={{ backgroundColor: bar }} />
          <View class="h-[3px] w-[40px] rounded-full" style={{ backgroundColor: bar }} />
        </View>
      </View>
    </View>
  );
}

function FontSelect(props: {
  testID: string;
  value: () => string;
  fonts: () => string[];
  onChange: (family: string | null) => void;
}) {
  const items = () => [
    { value: "", title: t("settings.appearance.fonts.system_default") },
    ...props.fonts().map((font) => ({ value: font, title: font })),
  ];
  return (
    <Select
      items={items()}
      value={props.value()}
      onChange={({ value }) => props.onChange(value || null)}
      accessibilityLabel={t("settings.appearance.fonts.ui")}
      placement="bottom"
      align="end"
      {...popupGlassProps("popover")}
      popupClass={`max-h-72 w-72 rounded-xl border border-border bg-popover/85 p-2 shadow-xl ${POPUP_MOTION_CLASS}`}
      searchable
      searchPlaceholder={t("settings.appearance.fonts.search")}
      searchAccessibilityLabel={t("settings.appearance.fonts.search")}
      searchTestID={`${props.testID}-search`}
      searchClass="mx-1 mb-1 rounded-(--radius) border border-border bg-background px-3 py-2 text-sm"
      empty={<Text class="px-2 py-3 text-center text-xs text-muted-foreground">{t("settings.appearance.fonts.no_matches")}</Text>}
      itemClass="group rounded-(--radius) px-2 py-1.5 hover:bg-accent selected:bg-accent/60"
      renderItem={(item) => (
        <View
          testID={item.value === "" ? `${props.testID}-system` : `${props.testID}-option-${item.value}`}
          class="flex-row items-center gap-2"
        >
          <Text
            class="min-w-0 flex-1 text-sm text-foreground"
            style={item.value ? { numberOfLines: 1, fontFamily: item.value } : { numberOfLines: 1 }}
          >
            {item.title}
          </Text>
          <If when={props.value() === item.value}><Icon name="check" size={13} color={token("muted-foreground")} /></If>
        </View>
      )}
      cleanable
      clearButton={<Icon name="x" size={12} color={token("muted-foreground")} />}
      clearButtonClass="absolute right-2 top-2 z-10 rounded-full p-1 hover:bg-accent"
      clearButtonAccessibilityLabel={t("settings.appearance.fonts.system_default")}
      trigger={
        <View role="button" testID={props.testID} class="h-9 w-64 cursor-pointer flex-row items-center rounded-(--radius) border border-border bg-background px-3 hover:bg-accent">
          <Text class="min-w-0 flex-1 text-sm text-foreground" style={props.value() ? { numberOfLines: 1, fontFamily: props.value() } : { numberOfLines: 1 }}>
            {props.value() || t("settings.appearance.fonts.system_default")}
          </Text>
          <Icon name="chevron-down" size={12} />
        </View>
      }
    />
  );
}

function ModeCard(props: { option: { value: ThemeMode; label: MessageKey }; selected: boolean; onPress: () => void }) {
  const value = () => props.option.value;
  return (
    <Button testID={`theme-mode-${props.option.value}`} class="items-center gap-1.5" onPress={props.onPress}>
      <View class={`h-16 w-[104px] overflow-hidden rounded-(--radius) border-2 ${props.selected ? "border-primary" : "border-border"}`}>
        <If when={value() === "system"}>
          <View class="h-full w-full flex-row">
            <View class="h-full w-[50px] overflow-hidden"><MiniWindow dark={false} /></View>
            <View class="h-full w-[50px] flex-row justify-end overflow-hidden"><MiniWindow dark={true} /></View>
          </View>
        </If>
        <If when={value() === "light"}><MiniWindow dark={false} /></If>
        <If when={value() === "dark"}><MiniWindow dark={true} /></If>
      </View>
      <View class="flex-row items-center gap-1.5">
        <View class={`h-3.5 w-3.5 items-center justify-center rounded-full border-2 ${props.selected ? "border-primary" : "border-muted-foreground"}`}>
          <If when={props.selected}><View class="h-1.5 w-1.5 rounded-full bg-primary" /></If>
        </View>
        <Text class="text-sm text-foreground">{t(props.option.label)}</Text>
      </View>
    </Button>
  );
}

interface UnifiedPluginEntry {
  readonly id: string;
  readonly key: string;
  readonly name: string;
  readonly version: string;
  readonly description?: string;
  readonly kind: "backend" | "ui" | "hybrid";
  readonly backend?: PluginPackageInfo;
  readonly uiTarget?: PluginUiExtensionTarget | null;
  readonly uiInstalled?: UiInstalledExtension | null;
}

function prettyExtensionName(id: string): string {
  const leaf = id.split(".").filter(Boolean).pop() ?? id;
  return leaf
    .split(/[-_]+/)
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(" ");
}

function localizedRecord(
  value: unknown,
  locale = appLocale(),
): string | undefined {
  if (!value) return undefined;
  if (typeof value === "string") return value.trim() || undefined;
  if (typeof value !== "object" || Array.isArray(value)) return undefined;
  const map = value as Record<string, unknown>;
  const candidate = map[locale] ?? map.en ?? Object.values(map)[0];
  return typeof candidate === "string" ? candidate.trim() || undefined : undefined;
}

function UnifiedPluginCard(props: {
  entry: () => UnifiedPluginEntry;
  runtime: () => PluginRuntimeState | undefined;
  onToggleBackend: (plugin: PluginPackageInfo) => void;
  onRetry?: () => void;
  onUpdateBackend?: (plugin: PluginPackageInfo) => Promise<"updated" | "up_to_date" | "not_found">;
  onRemove: (entry: UnifiedPluginEntry) => void;
  onReadConfig?: (
    plugin: PluginPackageInfo,
    key: string,
    sessionId?: string | null,
  ) => Promise<unknown>;
  onWriteConfig?: (
    plugin: PluginPackageInfo,
    key: string,
    value: unknown,
    sessionId?: string | null,
  ) => Promise<unknown>;
  currentSessionId?: () => string | null;
  onSetSecret?: (
    plugin: PluginPackageInfo,
    credential: string,
    secret: string,
  ) => Promise<unknown>;
  onClearSecret?: (
    plugin: PluginPackageInfo,
    credential: string,
  ) => Promise<unknown>;
  uiExtensions?: UiExtensionRegistry;
}) {
  const entry = () => props.entry();
  const backend = () => entry().backend;
  const runtime = () => props.runtime();
  const uiTarget = () => entry().uiTarget ?? null;
  const uiInstalled = () => entry().uiInstalled ?? null;
  const uiId = () => uiTarget()?.id ?? uiInstalled()?.id ?? null;
  const uiFeedUrl = () => uiTarget()?.feedUrl ?? uiInstalled()?.feedUrl ?? null;

  const uiPendingRestart = () => {
    const id = uiId();
    return Boolean(id && props.uiExtensions?.pendingRestart()[id]);
  };
  const uiDownloading = () => {
    const id = uiId();
    return Boolean(id && props.uiExtensions?.downloading()[id]);
  };

  const detailsOpen = signal(false);
  const uiActionMessage = signal("");
  const backendUpdating = signal(false);
  const isUpdating = () => uiDownloading() || backendUpdating();

  const extensionSettingsSections = () => {
    const sections = props.uiExtensions?.settingsSectionsFor("plugins") ?? [];
    if (sections.length === 0) return [];
    const ids = new Set<string>([entry().id]);
    const uId = uiId();
    if (uId) ids.add(uId);
    const bId = backend()?.id;
    if (bId) ids.add(bId);
    return sections.filter((sec) => ids.has(sec.extensionId));
  };

  const enabled = () => {
    const b = backend();
    const ui = uiInstalled();
    if (b && ui) return b.enabled && ui.enabled;
    if (b) return b.enabled;
    if (ui) return ui.enabled;
    return false;
  };

  const toggleEnabled = (nextChecked: boolean) => {
    const b = backend();
    const ui = uiInstalled();
    if (b && b.enabled !== nextChecked) {
      props.onToggleBackend(b);
    }
    if (ui && props.uiExtensions && ui.enabled !== nextChecked) {
      props.uiExtensions.setExtensionEnabled(ui.id, nextChecked);
    }
  };

  const installOrUpdateUi = async () => {
    const id = uiId();
    const b = backend();
    uiActionMessage.set("");
    let backendStatus: "updated" | "up_to_date" | "not_found" | null = null;
    let uiStatus: "installed" | "downloaded" | "up_to_date" | "unavailable" | null = null;
    const errors: string[] = [];

    if (b && props.onUpdateBackend) {
      backendUpdating.set(true);
      try {
        backendStatus = await props.onUpdateBackend(b);
      } catch (error) {
        errors.push(error instanceof Error ? error.message : String(error));
      } finally {
        backendUpdating.set(false);
      }
    }

    if (id && props.uiExtensions && (uiFeedUrl() || !uiInstalled())) {
      try {
        const result = await props.uiExtensions.installOrUpdateExtension(
          id,
          uiFeedUrl(),
          appLocale(),
        );
        uiStatus = result.status;
      } catch (error) {
        errors.push(error instanceof Error ? error.message : String(error));
      }
    }

    if (errors.length > 0 && backendStatus !== "updated" && uiStatus !== "downloaded" && uiStatus !== "installed") {
      uiActionMessage.set(errors.join(" · "));
    } else if (uiStatus === "installed") {
      uiActionMessage.set(t("ui_extensions.installed_active"));
    } else if (uiStatus === "downloaded") {
      uiActionMessage.set(t("ui_extensions.restart_to_apply"));
    } else if (backendStatus === "updated") {
      uiActionMessage.set(t("ui_extensions.backend_updated"));
    } else if (uiStatus === "up_to_date" || backendStatus === "up_to_date") {
      uiActionMessage.set(t("ui_extensions.up_to_date"));
    } else if (uiStatus === "unavailable") {
      uiActionMessage.set(t("ui_extensions.dev_unavailable"));
    }
  };

  const localizeRuntimeState = (state: string): string => {
    switch (state) {
      case "active":
        return t("ui_extensions.state.running");
      case "starting":
      case "restarting":
        return t("settings.plugins.state.starting");
      case "stopped":
        return t("settings.plugins.state.disabled");
      case "failed":
        return t("ui_extensions.state.failed");
      default:
        return state;
    }
  };

  const statusText = () => {
    const b = backend();
    const rt = runtime();
    const ui = uiInstalled();
    if (uiPendingRestart()) return t("ui_extensions.state.restart_required");
    if (b) {
      if (rt?.state) return localizeRuntimeState(rt.state);
      if (b.incompatible) return t("settings.plugins.state.incompatible");
      if (!enabled()) return t("settings.plugins.state.disabled");
      if (uiTarget() && !ui) return t("ui_extensions.state.ui_missing");
      if (ui?.state === "failed") return t("ui_extensions.state.failed");
      if (ui?.state === "incompatible") return t("ui_extensions.state.incompatible");
      return t("settings.plugins.state.enabled");
    }
    if (ui) {
      if (!ui.enabled) return t("ui_extensions.state.disabled");
      if (ui.state === "failed") return t("ui_extensions.state.failed");
      if (ui.state === "incompatible") return t("ui_extensions.state.incompatible");
      return t("ui_extensions.state.running");
    }
    return t("settings.plugins.state.disabled");
  };

  const isStatusError = () => {
    const b = backend();
    const rt = runtime();
    const ui = uiInstalled();
    return Boolean(
      b?.incompatible
      || rt?.state === "failed"
      || ui?.state === "failed"
      || ui?.state === "incompatible",
    );
  };

  const kindBadge = () => t(`ui_extensions.kind.${entry().kind}` as MessageKey);

  const hasDetails = () =>
    Boolean(
      runtime() ||
        uiInstalled() ||
        uiTarget() ||
        extensionSettingsSections().length > 0,
    );

  return (
    <View
      testID={`plugin-card-${entry().id}`}
      class="gap-2 rounded-xl border border-border bg-card/30 p-3.5"
    >
      <View class="flex-row items-center gap-3">
        <View class="min-w-0 flex-1 gap-0.5">
          <View class="flex-row items-center gap-2">
            <Text style={{ numberOfLines: 1 }} class="text-sm font-semibold text-foreground">
              {entry().name}
            </Text>
            <Text class="rounded bg-accent px-1.5 py-0.5 text-[10px] text-muted-foreground">
              {kindBadge()}
            </Text>
            <Text class="font-mono text-[11px] text-muted-foreground">
              {`v${entry().version}`}
            </Text>
          </View>
          <Text style={{ numberOfLines: 1 }} class="font-mono text-[11px] text-muted-foreground">
            {entry().id}
          </Text>
          <If when={Boolean(entry().description)}>
            <Text style={{ numberOfLines: 2 }} class="pt-0.5 text-xs leading-4 text-muted-foreground">
              {entry().description}
            </Text>
          </If>
        </View>

        <View class="shrink-0 flex-row items-center gap-2">
          <Text
            class={isStatusError()
              ? "rounded-full bg-destructive/15 px-2 py-0.5 text-[11px] font-medium text-destructive"
              : "rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground"}
          >
            {statusText()}
          </Text>

          <If when={uiPendingRestart()}>
            <Button
              testID={`plugin-ui-ext-restart-${entry().id}`}
              class="rounded-(--radius) bg-primary px-2.5 py-1"
              onPress={() => Application.restart()}
            >
              <Text class="text-xs text-primary-foreground">{t("ui_extensions.restart_now")}</Text>
            </Button>
          </If>

          <If when={!uiPendingRestart() && runtime()?.state === "failed" && Boolean(props.onRetry)}>
            <Button
              testID={`plugin-retry-${entry().id}`}
              class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent"
              onPress={() => props.onRetry?.()}
            >
              <Text class="text-xs text-foreground">{t("settings.plugins.retry")}</Text>
            </Button>
          </If>

          <If when={!uiPendingRestart() && runtime()?.state !== "failed" && Boolean(props.uiExtensions && uiTarget() && !uiInstalled())}>
            <Button
              testID={`plugin-ui-ext-install-${entry().id}`}
              disabled={uiDownloading()}
              class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent disabled:opacity-40"
              onPress={() => void installOrUpdateUi()}
            >
              <Text class="text-xs text-foreground">
                {t(uiDownloading() ? "ui_extensions.downloading" : "ui_extensions.install_local_ui")}
              </Text>
            </Button>
          </If>

          <If when={!uiPendingRestart() && runtime()?.state !== "failed" && Boolean((props.uiExtensions && uiInstalled() && uiFeedUrl()) || (backend() && props.onUpdateBackend))}>
            <Button
              testID={`plugin-ui-ext-update-${entry().id}`}
              disabled={isUpdating()}
              class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent disabled:opacity-40"
              onPress={() => void installOrUpdateUi()}
            >
              <Text class="text-xs text-foreground">
                {t(isUpdating() ? "ui_extensions.downloading" : "ui_extensions.check_update")}
              </Text>
            </Button>
          </If>

          <Switch
            testID={`theme-package-${entry().id}`}
            checked={enabled()}
            disabled={Boolean(backend()?.incompatible && !uiInstalled())}
            accessibilityLabel={t(
              enabled() ? "settings.plugins.toggle.disable" : "settings.plugins.toggle.enable",
              { name: entry().name },
            )}
            onChange={({ checked }) => toggleEnabled(checked)}
            trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary disabled:opacity-40"
            thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
          />

          <If when={hasDetails()}>
            <Button
              testID={`plugin-details-${entry().id}`}
              accessibilityLabel={t(detailsOpen() ? "ui_extensions.details.hide" : "ui_extensions.details.show")}
              class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-muted"
              onPress={() => detailsOpen.update((open) => !open)}
            >
              <Icon
                name={detailsOpen() ? "chevron-down" : "chevron-right"}
                size={13}
                color={token("muted-foreground")}
              />
            </Button>
          </If>

          <Button
            testID={`plugin-uninstall-${entry().id}`}
            accessibilityLabel={t("settings.plugins.uninstall.label", { name: entry().name })}
            class="rounded-(--radius) px-2 py-1 hover:bg-destructive/10"
            onPress={() => props.onRemove(entry())}
          >
            <Text class="text-xs text-destructive">{t("settings.plugins.uninstall.action")}</Text>
          </Button>
        </View>
      </View>

      <If when={Boolean(backend()?.incompatible)}>
        <Text class="rounded-(--radius) bg-destructive/10 px-2.5 py-1.5 text-xs text-destructive">
          {t("settings.plugins.incompatible", { detail: backend()?.incompatible ?? "" })}
        </Text>
      </If>

      <If when={Boolean(runtime()?.message)}>
        <Text class="rounded-(--radius) bg-destructive/10 px-2.5 py-1.5 text-xs text-destructive">
          {runtime()?.message}
        </Text>
      </If>

      <If when={Boolean(uiInstalled()?.error)}>
        <Text class="rounded-(--radius) bg-destructive/10 px-2.5 py-1.5 text-xs text-destructive">
          {uiInstalled()?.error}
        </Text>
      </If>

      <If when={Boolean(uiActionMessage())}>
        <Text class="text-xs text-muted-foreground">{uiActionMessage()}</Text>
      </If>

      <If when={hasDetails()}>
        <Collapsible
          open={detailsOpen()}
          reveal
          class="w-full min-w-0"
          content={
            <View class="gap-2.5 pt-1">
              <If when={extensionSettingsSections().length > 0}>
                <View
                  testID={`plugin-ext-settings-body-${entry().id}`}
                  class="gap-2.5 rounded-lg border border-border/70 bg-muted/20 p-3"
                >
                  <Each of={extensionSettingsSections()} key={(sec) => sec.id}>
                    {(sec) => (
                      <View testID={`extension-settings-${sec().id}`} class="gap-2">
                        <If when={sec().description}>
                          <Text class="text-xs text-muted-foreground">
                            {resolveLocalizedLabel(sec().description!, appLocale())}
                          </Text>
                        </If>
                        <ExtensionBoundary
                          extensionId={sec().extensionId}
                          slot={`settings:${sec().id}`}
                          render={() =>
                            sec().render({
                              api: props.uiExtensions!.apiFor(sec().extensionId),
                              extensionId: sec().extensionId,
                            })
                          }
                        />
                      </View>
                    )}
                  </Each>
                </View>
              </If>
              <If when={Boolean(runtime() || uiInstalled() || uiTarget())}>
                <View class="gap-1.5 rounded-(--radius) border border-border/70 bg-muted/25 px-3 py-2">
                  <If when={Boolean(runtime())}>
                    <View class="gap-0.5">
                      <Text class="text-[11px] font-medium text-foreground">
                        {`${t("ui_extensions.details.backend")} · ${runtime()?.state ?? ""}`}
                      </Text>
                      <Text class="font-mono text-[10px] text-muted-foreground">
                        {t("settings.plugins.metrics.resources", {
                          epoch: runtime()?.epoch ?? 0,
                          requests: runtime()?.metrics?.pendingRequests ?? 0,
                          queue: runtime()?.metrics?.queueDepth ?? 0,
                        })}
                      </Text>
                      <Text class="font-mono text-[10px] text-muted-foreground">
                        {t("settings.plugins.metrics.network", {
                          network: runtime()?.metrics?.networkBytes ?? 0,
                          storage: runtime()?.metrics?.storageBytes ?? 0,
                          timeout: runtime()?.metrics?.timedOutRequests ?? 0,
                          cancelled: runtime()?.metrics?.cancelledRequests ?? 0,
                          dropped: runtime()?.metrics?.droppedEvents ?? 0,
                        })}
                      </Text>
                    </View>
                  </If>
                  <If when={Boolean(uiInstalled() || uiTarget())}>
                    <View class="gap-0.5">
                      <Text class="text-[11px] font-medium text-foreground">
                        {t("ui_extensions.details.ui")}
                      </Text>
                      <Text class="font-mono text-[10px] text-muted-foreground">
                        {uiInstalled()
                          ? `${uiInstalled()!.id} · v${uiInstalled()!.version} (#${uiInstalled()!.build}) · API ${uiInstalled()!.api} · ${uiInstalled()!.state}`
                          : t("ui_extensions.paired_not_installed", { api: uiTarget()?.api ?? "1.0" })}
                      </Text>
                    </View>
                  </If>
                </View>
              </If>
            </View>
          }
        />
      </If>

      <If when={Boolean(backend() && (backend()!.contributions.config?.items?.length ?? 0) > 0)}>
        <PluginConfigEditor
          plugin={() => backend()!}
          read={props.onReadConfig}
          write={props.onWriteConfig}
          sessionId={props.currentSessionId}
        />
      </If>
      <If when={Boolean(backend())}>
        <PluginCredentialEditor
          plugin={() => backend()!}
          write={props.onSetSecret}
          clear={props.onClearSecret}
        />
      </If>
    </View>
  );
}

interface ThemePickerProps {
  section: "appearance" | "plugins";
  store: ThemeStore;
  packages: () => PluginPackageInfo[];
  runtime?: () => Record<string, PluginRuntimeState>;
  logs?: () => Record<string, unknown[]>;
  onRetryPackage?: (plugin: PluginPackageInfo) => void;
  error?: () => string | undefined;
  onDismissError?: () => void;
  onChange: () => void;
  heroEffect?: () => HeroEffectId;
  onHeroEffectChange?: (effect: HeroEffectId) => void;
  onLanguageChange: (language: LanguagePreference) => void;
  onTogglePackage: (plugin: PluginPackageInfo) => void;
  onRefreshPackages: () => void;
  onUpdateBackendPlugin?: (plugin: PluginPackageInfo) => Promise<"updated" | "up_to_date" | "not_found">;
  onInstallPlugin: (
    packagePath: string,
    rootPath: string,
    options?: {
      readonly packageFile?: { readonly name?: string; readonly base64: string } | null;
      readonly rootFile?: { readonly name?: string; readonly base64: string } | null;
    },
  ) => Promise<void>;
  onUninstallPlugin: (plugin: PluginPackageInfo) => void;
  conflicts?: () => PluginContributionConflict[];
  readPluginConfig?: (
    plugin: PluginPackageInfo,
    key: string,
    sessionId?: string | null,
  ) => Promise<unknown>;
  writePluginConfig?: (
    plugin: PluginPackageInfo,
    key: string,
    value: unknown,
    sessionId?: string | null,
  ) => Promise<unknown>;
  currentSessionId?: () => string | null;
  setPluginSecret?: (
    plugin: PluginPackageInfo,
    credential: string,
    secret: string,
  ) => Promise<unknown>;
  clearPluginSecret?: (
    plugin: PluginPackageInfo,
    credential: string,
  ) => Promise<unknown>;
  showFps?: () => boolean;
  onShowFpsChange?: (checked: boolean) => void;
  uiExtensions?: UiExtensionRegistry;
}

export function ThemePicker(props: ThemePickerProps) {
  const store = props.store;
  const pendingUninstall = signal<UnifiedPluginEntry | null>(null);
  const uninstallNotice = signal<{ message: string; restart: boolean } | null>(null);
  const manualInstallOpen = signal(false);
  const unifiedPlugins = computed<UnifiedPluginEntry[]>(() => {
    const rawBackendList = props.packages();
    const backendById = new Map<string, PluginPackageInfo>();
    for (const pkg of rawBackendList) {
      const existing = backendById.get(pkg.id);
      if (!existing || (pkg.enabled && !existing.enabled)) {
        backendById.set(pkg.id, pkg);
      }
    }
    const backendList = Array.from(backendById.values());
    const uiList = props.uiExtensions?.installed() ?? [];
    const uiById = new Map<string, UiInstalledExtension>();
    for (const ext of uiList) uiById.set(ext.id, ext);
    const consumedUiIds = new Set<string>();
    const entries: UnifiedPluginEntry[] = [];

    for (const pkg of backendList) {
      const uiTarget = pkg.ui_extensions?.desktop ?? null;
      const pairedId = uiTarget?.id ?? pkg.id;
      const uiInstalled = uiById.get(pairedId) ?? null;
      if (uiInstalled) consumedUiIds.add(uiInstalled.id);
      const kind = uiTarget || uiInstalled ? "hybrid" : "backend";
      const description = localizedRecord(pkg.contributions.description);
      entries.push({
        id: pkg.id,
        key: `pkg:${pkg.id}:${pkg.digest}`,
        name: pkg.name,
        version: pkg.version,
        description,
        kind,
        backend: pkg,
        uiTarget,
        uiInstalled,
      });
    }

    for (const ext of uiList) {
      if (consumedUiIds.has(ext.id)) continue;
      entries.push({
        id: ext.id,
        key: `ui:${ext.id}`,
        name: ext.name || prettyExtensionName(ext.id),
        version: ext.version,
        description: localizedRecord(ext.description),
        kind: "ui",
        uiInstalled: ext,
      });
    }

    entries.sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id));
    return entries;
  });
  const packagePath = signal("");
  const rootPath = signal("");
  const pickedPackage = signal<{ readonly name: string; readonly base64: string } | null>(null);
  const pickedRoot = signal<{ readonly name: string; readonly base64: string } | null>(null);
  const installError = signal("");
  const installing = signal(false);
  const closeManualInstall = () => {
    if (installing()) return;
    manualInstallOpen.set(false);
    installError.set("");
  };
  const pickInstallFile = async (target: "package" | "root") => {
    installError.set("");
    try {
      const picked = await Picker.pickFiles({
        multiple: false,
        filters: target === "package"
          ? [{ name: t("settings.plugins.signed.package_label"), extensions: ["pigpkg", "nshpkg"] }]
          : [{ name: t("settings.plugins.signed.root_label"), extensions: ["pub"] }],
        maxSize: target === "package" ? 32 * 1024 * 1024 : 1024 * 1024,
      });
      if (!picked || picked.length === 0) return;
      const item = picked[0];
      if (item.status !== "read" || !item.file) {
        installError.set(t("settings.plugins.signed.file_too_large", { name: item.name }));
        return;
      }
      const buffer = await item.file.arrayBuffer();
      const base64 = Buffer.from(new Uint8Array(buffer)).toString("base64");
      const name = item.name || item.file.name || (target === "package" ? "plugin.pigpkg" : "root.pub");
      if (target === "package") {
        pickedPackage.set({ name, base64 });
        packagePath.set(name);
      } else {
        pickedRoot.set({ name, base64 });
        rootPath.set(name);
      }
    } catch (error) {
      installError.set(errorMessage(error));
    }
  };
  const canSubmitManualInstall = () =>
    !installing()
    && Boolean(pickedPackage() || packagePath().trim())
    && Boolean(pickedRoot() || rootPath().trim());
  const submitManualInstall = async () => {
    if (!canSubmitManualInstall()) return;
    installing.set(true);
    installError.set("");
    try {
      await props.onInstallPlugin(packagePath().trim(), rootPath().trim(), {
        packageFile: pickedPackage(),
        rootFile: pickedRoot(),
      });
      packagePath.set("");
      rootPath.set("");
      pickedPackage.set(null);
      pickedRoot.set(null);
      manualInstallOpen.set(false);
    } catch (error) {
      installError.set(errorMessage(error));
    } finally {
      installing.set(false);
    }
  };
  const uiFont = () => store.fonts().ui ?? "";
  const monoFont = () => store.fonts().mono ?? "";
  const themeFilter = signal<ThemeFilter>("all");
  const themeQuery = signal("");
  const diagnosticsOpen = signal(false);
  const modKey = platform.os === "macos" ? "⌘" : "Ctrl+";
  const shortcuts: { keys: string; labelKey: MessageKey }[] = [
    { keys: `${modKey}K`, labelKey: "settings.appearance.shortcuts.search" },
    { keys: `${modKey}N`, labelKey: "settings.appearance.shortcuts.new_task" },
    { keys: `${modKey}B`, labelKey: "settings.appearance.shortcuts.toggle_sidebar" },
    { keys: `${modKey}J`, labelKey: "settings.appearance.shortcuts.toggle_right_panel" },
    { keys: "Ctrl+`", labelKey: "settings.appearance.shortcuts.toggle_terminal" },
    { keys: `${modKey},`, labelKey: "settings.appearance.shortcuts.toggle_settings" },
    { keys: `${modKey}+ / ${modKey}-`, labelKey: "settings.appearance.shortcuts.font_scale" },
    { keys: `${modKey}0`, labelKey: "settings.appearance.shortcuts.font_scale_reset" },
  ];
  const chooseUiFont = (family: string | null) => {
    store.setFonts(family ?? "", monoFont());
  };
  const chooseMonoFont = (family: string | null) => {
    store.setFonts(uiFont(), family ?? "");
  };
  const chooseLanguage = (value: LanguagePreference) => {
    setLanguagePreference(value);
    props.onLanguageChange(value);
  };
  const filteredThemes = () => {
    const query = themeQuery().trim().toLowerCase();
    const filter = themeFilter();
    return store.selectableThemes().filter((theme) => {
      if (filter !== "all" && themeModeOf(theme) !== filter) return false;
      return !query || theme.name.toLowerCase().includes(query) ||
        (theme.description ?? "").toLowerCase().includes(query);
    });
  };
  const chooseMode = (choice: ThemeMode) => {
    const active = store.active();
    if (choice === "system") {
      if (active.mode) store.select(DEFAULT_THEME_ID);
      store.setMode(choice);
    } else if (active.mode && active.mode !== choice) {
      const base = active.name.replace(/ (Light|Dark)$/i, "");
      const match = store.selectableThemes().find((theme) =>
        theme.mode === choice && theme.name.replace(/ (Light|Dark)$/i, "") === base
      );
      if (match) store.select(match.id);
      else {
        store.select(DEFAULT_THEME_ID);
        store.setMode(choice);
      }
    } else {
      store.setMode(choice);
    }
    props.onChange();
  };
  const activeStylePacks = () => store.activeStylePacks();
  return (
    <View
      testID={props.section === "appearance" ? "theme-picker" : "plugin-manager-page"}
      class="relative min-w-0 flex-1 bg-background"
    >
      <Scroll class="flex-1" fadingEdgeLength={{ start: 10, end: 18 }}>
        <View class="w-full max-w-[960px] gap-6 p-6">
          <View class="flex-row items-center justify-between gap-4 border-b border-border pb-4">
            <View class="min-w-0 flex-1 gap-2">
              <Text class="text-xl font-semibold text-foreground">
                {t(props.section === "appearance" ? "settings.appearance.title" : "settings.plugins.title")}
              </Text>
              <Text class="text-sm text-muted-foreground">
                {t(props.section === "appearance" ? "settings.appearance.description" : "settings.plugins.description")}
              </Text>
            </View>
            <If when={props.section === "plugins"}>
              <Button
                testID="plugin-manual-install-open"
                class="shrink-0 flex-row items-center gap-1.5 rounded-(--radius) border border-border px-3 py-1.5 hover:bg-accent"
                onPress={() => {
                  installError.set("");
                  manualInstallOpen.set(true);
                }}
              >
                <Icon name="upload" size={14} color={token("foreground")} />
                <Text class="text-xs font-medium text-foreground">
                  {t("settings.plugins.signed.manual_button")}
                </Text>
              </Button>
            </If>
          </View>
          <If when={props.section === "appearance"}>
            <View class="gap-6">
              <View class="gap-3">
                <View class="flex-row items-center justify-between gap-3">
                  <View class="flex-row flex-wrap gap-2">
                    <Each of={THEME_FILTERS} key={(option) => option.value}>
                      {(option) => (
                        <Button
                          testID={`theme-filter-${option().value}`}
                          selected={themeFilter() === option().value}
                          class="rounded-full border border-border px-3 py-1 text-muted-foreground selected:border-foreground selected:text-foreground"
                          onPress={() => themeFilter.set(option().value)}
                        >
                          <Text class="text-xs">{t(option().label)}</Text>
                        </Button>
                      )}
                    </Each>
                  </View>
                  <View class="relative w-[200px]">
                    <Input
                      testID="theme-search"
                      value={themeQuery()}
                      onChange={({ value: text }) => themeQuery.set(text)}
                      placeholder={t("settings.appearance.search")}
                      class="w-full rounded-(--radius) border border-border bg-background pl-8 pr-3 py-2 selection:bg-foreground text-xs text-foreground placeholder:text-muted-foreground"
                    />
                    <Icon name="search" size={13} color={token("muted-foreground")} class="absolute left-2 top-1/2 -translate-y-1/2" />
                  </View>
                </View>
                <View class="flex-row flex-wrap gap-2">
                  <Each of={filteredThemes()} key={(theme) => theme.id}>
                    {(theme) => (
                      <Button
                        testID={`theme-option-${theme().id}`}
                        selected={store.activeId() === theme().id}
                        accessibilityLabel={t("settings.appearance.select", { name: theme().name })}
                        class="w-[132px] shrink-0 flex-col items-stretch gap-2 rounded-xl border border-border bg-card p-2 hover:bg-accent/30"
                        style={{ borderColor: store.activeId() === theme().id ? themePreviewColor(theme(), "primary", themeModeOf(theme())) : undefined }}
                        onPress={() => {
                          store.select(theme().id);
                          props.onChange();
                        }}
                      >
                        <View class="h-[54px] w-full gap-1 overflow-hidden rounded-md p-[7px]" style={{ backgroundColor: themePreviewColor(theme(), "background", themeModeOf(theme())) }}>
                          <View class="h-1 w-10 rounded-full" style={{ backgroundColor: themePreviewColor(theme(), "primary", themeModeOf(theme())) }} />
                          <View class="h-1 w-[66px] rounded-full opacity-70" style={{ backgroundColor: themePreviewColor(theme(), "foreground", themeModeOf(theme())) }} />
                          <View class="h-1 w-[34px] rounded-full opacity-40" style={{ backgroundColor: themePreviewColor(theme(), "foreground", themeModeOf(theme())) }} />
                        </View>
                        <View class="flex-row items-center justify-between gap-1">
                          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">{theme().name}</Text>
                          <Text class="shrink-0 text-xs text-muted-foreground">{t(themeModeOf(theme()) === "dark" ? "settings.appearance.badge.dark" : "settings.appearance.badge.light")}</Text>
                        </View>
                      </Button>
                    )}
                  </Each>
                  <If when={filteredThemes().length === 0}>
                    <Text class="py-3 text-sm text-muted-foreground">{t("settings.appearance.no_matches")}</Text>
                  </If>
                </View>
              </View>
              <View class="gap-3">
                <View class="gap-1">
                  <Text class="text-lg font-semibold text-foreground">{t("settings.appearance.mode.title")}</Text>
                  <Text class="text-sm text-muted-foreground">{t("settings.appearance.mode.description")}</Text>
                </View>
                <View class="flex-row flex-wrap gap-4">
                  <Each of={MODE_OPTIONS} key={(option) => option.value}>
                    {(option) => (
                      <ModeCard
                        option={option()}
                        selected={store.mode() === option().value}
                        onPress={() => chooseMode(option().value)}
                      />
                    )}
                  </Each>
                </View>
              </View>
              <If when={props.heroEffect && props.onHeroEffectChange}>
                <View class="gap-3">
                  <View class="gap-1">
                    <Text class="text-lg font-semibold text-foreground">{t("settings.appearance.hero_effect.title")}</Text>
                    <Text class="text-sm text-muted-foreground">{t("settings.appearance.hero_effect.description")}</Text>
                  </View>
                  <View class="items-center justify-center rounded-xl border border-border bg-background/80 px-4 py-3">
                    <HeroWordmark effect={props.heroEffect!} compact testID="settings-hero-effect-preview" />
                  </View>
                  <View class="flex-row flex-wrap gap-2">
                    <Each of={HERO_EFFECT_OPTIONS} key={(option) => option.id}>
                      {(option) => {
                        const selected = () => !props.uiExtensions?.activeHeroId() && props.heroEffect!() === option().id;
                        return (
                          <Button
                            testID={`hero-effect-${option().id}`}
                            selected={selected()}
                            class="w-[216px] flex-col items-start gap-1 rounded-xl border border-border bg-card px-3 py-2.5 hover:bg-accent/40 selected:border-primary selected:bg-accent/30"
                            onPress={() => {
                              props.uiExtensions?.setActiveHero(null);
                              props.onHeroEffectChange!(option().id);
                            }}
                          >
                            <View class="w-full flex-row items-center justify-between gap-2">
                              <Text class="text-sm font-medium text-foreground">{t(option().labelKey)}</Text>
                              <If when={selected()}>
                                <Icon name="check" size={13} color={token("primary")} />
                              </If>
                            </View>
                            <Text style={{ numberOfLines: 2 }} class="text-xs leading-4 text-muted-foreground">
                              {t(option().descriptionKey)}
                            </Text>
                          </Button>
                        );
                      }}
                    </Each>
                    <Each of={props.uiExtensions?.heroes() ?? []} key={(hero) => hero.id}>
                      {(hero) => {
                        const selected = () => props.uiExtensions?.activeHeroId() === hero().id;
                        return (
                          <Button
                            testID={`hero-ext-${hero().id}`}
                            selected={selected()}
                            class="w-[216px] flex-col items-start gap-1 rounded-xl border border-border bg-card px-3 py-2.5 hover:bg-accent/40 selected:border-primary selected:bg-accent/30"
                            onPress={() => props.uiExtensions?.setActiveHero(hero().id)}
                          >
                            <View class="w-full flex-row items-center justify-between gap-2">
                              <Text class="text-sm font-medium text-foreground">
                                {resolveLocalizedLabel(hero().name, appLocale())}
                              </Text>
                              <If when={selected()}>
                                <Icon name="check" size={13} color={token("primary")} />
                              </If>
                            </View>
                            <Text style={{ numberOfLines: 2 }} class="text-xs leading-4 text-muted-foreground">
                              {hero().description
                                ? resolveLocalizedLabel(hero().description!, appLocale())
                                : hero().extensionId}
                            </Text>
                          </Button>
                        );
                      }}
                    </Each>
                  </View>
                </View>
              </If>
              <View testID="settings-activity-motion" class="gap-3">
                <View class="gap-1">
                  <Text class="text-lg font-semibold text-foreground">{t("settings.appearance.activity_motion.title")}</Text>
                  <Text class="text-sm text-muted-foreground">{t("settings.appearance.activity_motion.description")}</Text>
                </View>
                <View
                  testID="settings-activity-motion-preview"
                  class="relative flex-row items-center gap-4 overflow-hidden rounded-xl border border-border bg-background/80 px-5 py-4"
                >
                  <If when={store.orbStyle() === "auto"}>
                    <ActivityOrb variant="solving" size={44} themeStore={store} ignorePreference />
                  </If>
                  <If when={store.orbStyle() === "classic"}>
                    <View class="h-11 w-11 items-center justify-center">
                      <Icon name="loader-circle" size={24} class="animate-spin" color={token("muted-foreground")} />
                    </View>
                  </If>
                  <If when={store.orbStyle() !== "auto" && store.orbStyle() !== "classic"}>
                    <ActivityOrb variant={store.orbStyle() as OrbVariant} size={44} themeStore={store} ignorePreference />
                  </If>
                  <View class="min-w-0 flex-1 gap-1">
                    <View class="flex-row items-center gap-2">
                      <Text class="text-sm font-semibold text-foreground">{t(orbLabelKey(store.orbStyle()))}</Text>
                      <If when={store.borderBeam() !== "off"}>
                        <Text class="rounded-full bg-accent px-2 py-0.5 text-[11px] text-muted-foreground">
                          {t(beamLabelKey(store.borderBeam()))}
                        </Text>
                      </If>
                    </View>
                    <Text class="text-xs text-muted-foreground">
                      {store.orbStyle() === "auto"
                        ? t("settings.appearance.activity_motion.preview_auto_hint")
                        : t("settings.appearance.activity_motion.preview_status")}
                    </Text>
                  </View>
                  <If when={store.orbStyle() === "auto"}>
                    <View class="shrink-0 flex-row items-center gap-2 rounded-lg border border-border/70 bg-card/70 px-2.5 py-1.5">
                      <Each of={AUTO_PREVIEW_ORBS} key={(v) => v}>
                        {(variant) => (
                          <ActivityOrb variant={variant()} size={20} themeStore={store} ignorePreference />
                        )}
                      </Each>
                    </View>
                  </If>
                  <ActiveBorderBeam themeStore={store} borderRadius={12} />
                </View>

                <View class="gap-2">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.appearance.activity_motion.orb_label")}</Text>
                  <View class="flex-row flex-wrap gap-2">
                    <Each of={ORB_PREFERENCE_OPTIONS} key={(option) => option}>
                      {(option) => {
                        const selected = () => store.orbStyle() === option();
                        return (
                          <Button
                            testID={`appearance-orb-${option()}`}
                            selected={selected()}
                            class="w-[152px] flex-row items-center gap-2.5 rounded-xl border border-border bg-card px-3 py-2 hover:bg-accent/40 selected:border-primary selected:bg-accent/30"
                            onPress={() => store.setOrbStyle(option())}
                          >
                            <If when={option() === "classic"}>
                              <View class="h-6 w-6 shrink-0 items-center justify-center">
                                <Icon name="loader-circle" size={16} color={token("muted-foreground")} />
                              </View>
                            </If>
                            <If when={option() === "auto"}>
                              <ActivityOrb
                                variant="solving"
                                size={24}
                                themeStore={store}
                                ignorePreference
                                phase={selected() ? null : 0.6}
                              />
                            </If>
                            <If when={option() !== "auto" && option() !== "classic"}>
                              <ActivityOrb
                                variant={option() as OrbVariant}
                                size={24}
                                themeStore={store}
                                ignorePreference
                                phase={selected() ? null : 0.6}
                              />
                            </If>
                            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs font-medium text-foreground">
                              {t(orbLabelKey(option()))}
                            </Text>
                            <If when={selected()}>
                              <Icon name="check" size={12} color={token("primary")} />
                            </If>
                          </Button>
                        );
                      }}
                    </Each>
                  </View>
                </View>

                <View class="flex-row items-center justify-between gap-4 rounded-xl border border-border bg-card/40 px-4 py-3">
                  <Text class="text-sm font-medium text-foreground">{t("settings.appearance.activity_motion.beam_label")}</Text>
                  <View class="flex-row items-center gap-1 rounded-lg border border-border bg-muted/40 p-1">
                    <Each of={BORDER_BEAM_OPTIONS} key={(option) => option}>
                      {(option) => {
                        const selected = () => store.borderBeam() === option();
                        return (
                          <Button
                            testID={`appearance-beam-${option()}`}
                            selected={selected()}
                            class="rounded-md px-2.5 py-1 text-muted-foreground hover:bg-accent/60 selected:bg-background selected:text-foreground selected:shadow-xs"
                            onPress={() => store.setBorderBeam(option())}
                          >
                            <Text class="text-xs font-medium">{t(beamLabelKey(option()))}</Text>
                          </Button>
                        );
                      }}
                    </Each>
                  </View>
                </View>
              </View>
              <ShortcutsSettingsSection />
              <If when={(props.uiExtensions?.backgrounds().length ?? 0) > 0}>
                <View testID="extension-backgrounds-section" class="gap-3">
                  <View class="gap-1">
                    <Text class="text-lg font-semibold text-foreground">{t("ui_extensions.backgrounds.title")}</Text>
                    <Text class="text-sm text-muted-foreground">{t("ui_extensions.backgrounds.description")}</Text>
                  </View>
                  <View class="flex-row flex-wrap gap-2">
                    <Button
                      testID="extension-bg-none"
                      selected={props.uiExtensions?.activeBackgroundId() === null}
                      class="w-[216px] flex-col items-start gap-1 rounded-xl border border-border bg-card px-3 py-2.5 hover:bg-accent/40 selected:border-primary selected:bg-accent/30"
                      onPress={() => props.uiExtensions?.setActiveBackground(null)}
                    >
                      <View class="w-full flex-row items-center justify-between gap-2">
                        <Text class="text-sm font-medium text-foreground">{t("ui_extensions.backgrounds.none")}</Text>
                        <If when={props.uiExtensions?.activeBackgroundId() === null}>
                          <Icon name="check" size={13} color={token("primary")} />
                        </If>
                      </View>
                      <Text style={{ numberOfLines: 2 }} class="text-xs leading-4 text-muted-foreground">
                        {t("ui_extensions.backgrounds.none_description")}
                      </Text>
                    </Button>
                    <Each of={props.uiExtensions?.backgrounds() ?? []} key={(bg) => bg.id}>
                      {(bg) => {
                        const selected = () => props.uiExtensions?.activeBackgroundId() === bg().id;
                        return (
                          <Button
                            testID={`extension-bg-${bg().id}`}
                            selected={selected()}
                            class="w-[216px] flex-col items-start gap-1 rounded-xl border border-border bg-card px-3 py-2.5 hover:bg-accent/40 selected:border-primary selected:bg-accent/30"
                            onPress={() => props.uiExtensions?.setActiveBackground(bg().id)}
                          >
                            <View class="w-full flex-row items-center justify-between gap-2">
                              <Text class="text-sm font-medium text-foreground">
                                {resolveLocalizedLabel(bg().name, appLocale())}
                              </Text>
                              <If when={selected()}>
                                <Icon name="check" size={13} color={token("primary")} />
                              </If>
                            </View>
                            <Text style={{ numberOfLines: 2 }} class="text-xs leading-4 text-muted-foreground">
                              {bg().description
                                ? resolveLocalizedLabel(bg().description!, appLocale())
                                : bg().extensionId}
                            </Text>
                          </Button>
                        );
                      }}
                    </Each>
                  </View>
                </View>
              </If>
              <Each of={props.uiExtensions?.settingsSectionsFor("appearance") ?? []} key={(sec) => sec.id}>
                {(sec) => (
                  <View testID={`extension-settings-${sec().id}`} class="gap-2 rounded-xl border border-border p-4">
                    <Text class="text-sm font-semibold text-foreground">
                      {resolveLocalizedLabel(sec().title, appLocale())}
                    </Text>
                    <If when={sec().description}>
                      <Text class="text-xs text-muted-foreground">
                        {resolveLocalizedLabel(sec().description!, appLocale())}
                      </Text>
                    </If>
                    <ExtensionBoundary
                      extensionId={sec().extensionId}
                      slot={`settings:${sec().id}`}
                      render={() =>
                        sec().render({
                          api: props.uiExtensions!.apiFor(sec().extensionId),
                          extensionId: sec().extensionId,
                        })
                      }
                    />
                  </View>
                )}
              </Each>
              <View class="gap-3">
                <Text class="text-lg font-semibold text-foreground">{t("settings.appearance.localization.title")}</Text>
                <View class="rounded-xl border border-border">
                  <View class="flex-row items-center gap-4 border-b border-border p-4">
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-sm font-medium text-foreground">{t("settings.appearance.language.label")}</Text>
                      <Text class="text-xs text-muted-foreground">{t("settings.appearance.language.description")}</Text>
                    </View>
                    <Select
                      items={LANGUAGE_OPTIONS.map((option) => ({ value: option.value, title: t(option.labelKey) }))}
                      value={languagePreference()}
                      onChange={({ value }) => {
                        if (value !== null) chooseLanguage(value as LanguagePreference);
                      }}
                      accessibilityLabel={t("settings.appearance.language.label")}
                      placement="bottom"
                      align="end"
                      {...popupGlassProps("menu")}
                      popupClass={`w-64 rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                      itemClass="rounded-(--radius) px-3 py-2 hover:bg-accent selected:bg-accent/60"
                      renderItem={(item) => (
                        <View testID={`language-option-${item.value}`}>
                          <Text class="text-sm text-foreground">{item.title}</Text>
                        </View>
                      )}
                      trigger={
                        <View role="button" testID="language-select" class="h-9 w-64 cursor-pointer flex-row items-center rounded-(--radius) border border-border bg-background px-3 hover:bg-accent">
                          <Text class="flex-1 text-sm text-foreground">{languageLabel(languagePreference())}</Text>
                          <Icon name="chevron-down" size={12} />
                        </View>
                      }
                    />
                  </View>
                  <View class="flex-row items-center gap-4 border-b border-border p-4">
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-sm font-medium text-foreground">{t("settings.appearance.fonts.ui")}</Text>
                      <Text class="text-xs text-muted-foreground">{t("settings.appearance.fonts.ui_description")}</Text>
                    </View>
                    <FontSelect testID="ui-font-select" value={() => uiFont()} fonts={() => store.fontFamilies()} onChange={chooseUiFont} />
                  </View>
                  <View class="flex-row items-center gap-4 border-b border-border p-4">
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-sm font-medium text-foreground">{t("settings.appearance.fonts.mono")}</Text>
                      <Text class="text-xs text-muted-foreground">{t("settings.appearance.fonts.mono_description")}</Text>
                    </View>
                    <FontSelect testID="mono-font-select" value={() => monoFont()} fonts={() => store.fontFamilies()} onChange={chooseMonoFont} />
                  </View>
                  <View class="flex-row items-center gap-4 border-b border-border p-4">
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-sm font-medium text-foreground">{t("settings.appearance.display.font_scale")}</Text>
                      <Text class="text-xs text-muted-foreground">{t("settings.appearance.display.font_scale_description")}</Text>
                    </View>
                    <View class="flex-row items-center gap-1 rounded-lg border border-border bg-muted/40 p-1">
                      <Each of={FONT_SCALE_PRESETS} key={(preset) => String(preset)}>
                        {(preset) => {
                          const selected = () => Math.abs(store.fontScalePref() - preset()) < 0.01;
                          return (
                            <Button
                              testID={`appearance-font-scale-${Math.round(preset() * 100)}`}
                              selected={selected()}
                              class="rounded-md px-2.5 py-1 text-muted-foreground hover:bg-accent/60 selected:bg-background selected:text-foreground selected:shadow-xs"
                              onPress={() => store.setFontScalePref(preset())}
                            >
                              <Text class="text-xs font-medium">{`${Math.round(preset() * 100)}%`}</Text>
                            </Button>
                          );
                        }}
                      </Each>
                    </View>
                  </View>
                  <View class="flex-row items-center gap-4 border-b border-border p-4">
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-sm font-medium text-foreground">{t("settings.appearance.display.turn_fold")}</Text>
                      <Text class="text-xs text-muted-foreground">{t("settings.appearance.display.turn_fold_description")}</Text>
                    </View>
                    <View class="flex-row items-center gap-1 rounded-lg border border-border bg-muted/40 p-1">
                      <Each of={TURN_FOLD_OPTIONS} key={(option) => option.value}>
                        {(option) => {
                          const selected = () => store.turnFoldMode() === option().value;
                          return (
                            <Button
                              testID={`appearance-turn-fold-${option().value}`}
                              selected={selected()}
                              class="rounded-md px-2.5 py-1 text-muted-foreground hover:bg-accent/60 selected:bg-background selected:text-foreground selected:shadow-xs"
                              onPress={() => store.setTurnFoldMode(option().value)}
                            >
                              <Text class="text-xs font-medium">{t(option().labelKey)}</Text>
                            </Button>
                          );
                        }}
                      </Each>
                    </View>
                  </View>
                  <View class="flex-row items-center gap-4 p-4">
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-sm font-medium text-foreground">{t("settings.appearance.display.window_glass")}</Text>
                      <Text class="text-xs text-muted-foreground">{t("settings.appearance.display.window_glass_description")}</Text>
                    </View>
                    <Switch
                      testID="appearance-window-glass"
                      checked={store.windowGlass()}
                      accessibilityLabel={t("settings.appearance.display.window_glass")}
                      onChange={({ checked }) => store.setWindowGlass(checked)}
                      trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                      thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
                    />
                  </View>
                </View>
              </View>
              <If when={activeStylePacks().length > 0}>
                <View class="gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.appearance.style_packs.active")}</Text>
                  <Text style={{ userSelect: "text" }} class="text-xs leading-5 text-muted-foreground">
                    {activeStylePacks().map((theme) => theme.name).join("、")}
                  </Text>
                </View>
              </If>
              <If when={props.error?.()}>
                <Text style={{ userSelect: "text" }} class="text-xs leading-5 text-destructive">{props.error?.()}</Text>
              </If>
              <Text class="text-xs leading-5 text-muted-foreground">
                {t("settings.appearance.style_packs.note")}
              </Text>
              <View testID="appearance-shortcuts" class="gap-3">
                <Text class="text-lg font-semibold text-foreground">{t("settings.appearance.shortcuts.title")}</Text>
                <View class="rounded-xl border border-border">
                  <Each of={shortcuts} key={(item) => item.labelKey}>
                    {(item) => (
                      <View class="flex-row items-center justify-between gap-4 border-b border-border px-4 py-2.5 last:border-b-0">
                        <Text class="text-sm text-foreground">{t(item().labelKey)}</Text>
                        <Text class="rounded border border-border bg-muted px-2 py-0.5 font-mono text-xs text-muted-foreground">
                          {item().keys}
                        </Text>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
              <If when={Boolean(props.showFps && props.onShowFpsChange)}>
                <View testID="appearance-diagnostics" class="rounded-xl border border-border">
                  <Button
                    testID="appearance-diagnostics-toggle"
                    class="flex-row items-center justify-between gap-3 px-4 py-3 hover:bg-accent/50"
                    onPress={() => diagnosticsOpen.update((open) => !open)}
                  >
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-sm font-medium text-foreground">{t("settings.appearance.diagnostics.title")}</Text>
                      <Text class="text-xs text-muted-foreground">{t("settings.appearance.diagnostics.description")}</Text>
                    </View>
                    <Icon name={diagnosticsOpen() ? "chevron-down" : "chevron-right"} size={14} color={token("muted-foreground")} />
                  </Button>
                  <If when={diagnosticsOpen()}>
                    <View class="flex-row items-center gap-4 border-t border-border p-4">
                      <View class="min-w-0 flex-1 gap-0.5">
                        <Text class="text-sm font-medium text-foreground">{t("settings.developer.show_fps.label")}</Text>
                        <Text class="text-xs text-muted-foreground">{t("settings.developer.show_fps.description")}</Text>
                      </View>
                      <Switch
                        testID="developer-show-fps"
                        checked={props.showFps!()}
                        accessibilityLabel={t("settings.developer.show_fps.label")}
                        onChange={({ checked }) => props.onShowFpsChange!(checked)}
                        trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                        thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
                      />
                    </View>
                  </If>
                </View>
              </If>
            </View>
          </If>
          <If when={props.section === "plugins"}>
            <View class="gap-6">
              <If when={props.error?.()}>
                <View class="flex-row items-start gap-2 rounded-(--radius) bg-destructive/10 px-3 py-2">
                  <Text style={{ userSelect: "text" }} class="min-w-0 flex-1 text-xs leading-5 text-destructive">{props.error?.()}</Text>
                  <If when={Boolean(props.onDismissError)}>
                    <Button
                      testID="plugins-error-dismiss"
                      accessibilityLabel={t("common.close")}
                      class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-destructive/20"
                      onPress={() => props.onDismissError?.()}
                    >
                      <Icon name="x" size={12} color={token("destructive")} />
                    </Button>
                  </If>
                </View>
              </If>
              <View class="gap-2">
                <View class="flex-row items-center gap-2">
                  <Text class="flex-1 text-xs font-medium text-muted-foreground">{t("settings.plugins.installed.title")}</Text>
                  <If when={Object.keys(props.uiExtensions?.pendingRestart() ?? {}).length > 0}>
                    <Button
                      testID="ui-extensions-restart"
                      class="rounded-(--radius) bg-primary px-2.5 py-1"
                      onPress={() => Application.restart()}
                    >
                      <Text class="text-xs text-primary-foreground">{t("ui_extensions.restart_now")}</Text>
                    </Button>
                  </If>
                  <Button
                    testID="theme-plugins-refresh"
                    accessibilityLabel={t("settings.plugins.installed.refresh_label")}
                    class="rounded-(--radius) px-2 py-1 hover:bg-muted"
                    onPress={() => {
                      props.onRefreshPackages();
                      props.uiExtensions?.refreshInstalledList();
                    }}
                  >
                    <View class="flex-row items-center gap-1">
                      <Icon name="refresh-cw" size={12} />
                      <Text class="text-xs text-muted-foreground">{t("settings.plugins.installed.refresh")}</Text>
                    </View>
                  </Button>
                </View>
                <If when={uninstallNotice()}>
                  {(notice) => (
                    <View class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-muted/40 px-3 py-2">
                      <Text class="min-w-0 flex-1 text-xs text-foreground">{notice().message}</Text>
                      <If when={notice().restart}>
                        <Button
                          testID="plugin-uninstall-restart"
                          class="rounded-(--radius) bg-primary px-2.5 py-1"
                          onPress={() => Application.restart()}
                        >
                          <Text class="text-xs text-primary-foreground">{t("ui_extensions.restart_now")}</Text>
                        </Button>
                      </If>
                      <Button
                        accessibilityLabel={t("common.close")}
                        class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
                        onPress={() => uninstallNotice.set(null)}
                      >
                        <Icon name="x" size={12} color={token("muted-foreground")} />
                      </Button>
                    </View>
                  )}
                </If>
                <If when={unifiedPlugins().length === 0}>
                  <View class="items-center rounded-xl border border-dashed border-border px-6 py-10">
                    <Text class="text-sm text-muted-foreground">{t("settings.plugins.installed.empty")}</Text>
                  </View>
                </If>
                <Each of={unifiedPlugins()} key={(entry) => entry.key}>
                  {(entry) => (
                    <UnifiedPluginCard
                      entry={entry}
                      runtime={() => {
                        const backend = entry().backend;
                        return backend && props.runtime ? props.runtime()[pluginInstance(backend)] : undefined;
                      }}
                      onToggleBackend={(value) => props.onTogglePackage(value)}
                      onRetry={() => {
                        const backend = entry().backend;
                        if (backend) props.onRetryPackage?.(backend);
                      }}
                      onUpdateBackend={props.onUpdateBackendPlugin}
                      onRemove={(target) => pendingUninstall.set(target)}
                      onReadConfig={props.readPluginConfig}
                      onWriteConfig={props.writePluginConfig}
                      currentSessionId={props.currentSessionId}
                      onSetSecret={props.setPluginSecret}
                      onClearSecret={props.clearPluginSecret}
                      uiExtensions={props.uiExtensions}
                    />
                  )}
                </Each>
                <If when={(props.conflicts?.()?.length ?? 0) > 0}>
                  <View class="gap-1 rounded-(--radius) border border-destructive/30 bg-destructive/10 p-3">
                    <Text class="text-xs font-medium text-destructive">
                      {t("settings.plugins.conflicts.title")}
                    </Text>
                    <Each
                      of={props.conflicts?.() ?? []}
                      key={(conflict) => `${conflict.kind}:${conflict.name}`}
                    >
                      {(conflict) => (
                        <Text
                          testID={`plugin-conflict-${conflict().kind}-${conflict().name}`}
                          class="text-[10px] leading-4 text-destructive"
                        >
                          {t("settings.plugins.conflicts.conflict", {
                            kind: conflict().kind,
                            name: conflict().name,
                            winner: conflict().winner,
                            losers: conflict().losers.join(", "),
                          })}
                        </Text>
                      )}
                    </Each>
                  </View>
                </If>
              </View>
              <If when={pendingUninstall()}>
                {(target) => (
                  <View class="gap-2 rounded-(--radius) border border-destructive/30 bg-destructive/10 p-3">
                    <Text class="text-xs text-foreground">{t("settings.plugins.uninstall.confirm", { name: target().name })}</Text>
                    <View class="flex-row gap-2">
                      <Button
                        testID="plugin-uninstall-confirm"
                        class="rounded-(--radius) bg-destructive px-3 py-1"
                        onPress={() => {
                          const current = target();
                          pendingUninstall.set(null);
                          void (async () => {
                            if (current.backend) {
                              props.onUninstallPlugin(current.backend);
                            }
                            if (current.uiInstalled && props.uiExtensions) {
                              try {
                                const result = await props.uiExtensions.uninstallExtension(current.uiInstalled.id);
                                if (result.restartRecommended) {
                                  uninstallNotice.set({
                                    message: t("ui_extensions.uninstalled_restart"),
                                    restart: true,
                                  });
                                }
                              } catch (error) {
                                uninstallNotice.set({
                                  message: errorMessage(error),
                                  restart: false,
                                });
                              }
                            }
                          })();
                        }}
                      >
                        <Text class="text-xs text-background">{t("settings.plugins.uninstall.confirm_action")}</Text>
                      </Button>
                      <Button testID="plugin-uninstall-cancel" class="rounded-(--radius) px-3 py-1 hover:bg-muted" onPress={() => pendingUninstall.set(null)}>
                        <Text class="text-xs">{t("common.cancel")}</Text>
                      </Button>
                    </View>
                  </View>
                )}
              </If>
              <If
                when={
                  (props.uiExtensions?.settingsSectionsFor("plugins") ?? []).some((sec) =>
                    !unifiedPlugins().some(
                      (entry) =>
                        entry.id === sec.extensionId ||
                        entry.backend?.id === sec.extensionId ||
                        entry.uiInstalled?.id === sec.extensionId ||
                        entry.uiTarget?.id === sec.extensionId,
                    ),
                  )
                }
              >
                <View testID="ui-extensions-settings-sections" class="gap-2">
                  <Each
                    of={(props.uiExtensions?.settingsSectionsFor("plugins") ?? []).filter((sec) =>
                      !unifiedPlugins().some(
                        (entry) =>
                          entry.id === sec.extensionId ||
                          entry.backend?.id === sec.extensionId ||
                          entry.uiInstalled?.id === sec.extensionId ||
                          entry.uiTarget?.id === sec.extensionId,
                      ),
                    )}
                    key={(sec) => sec.id}
                  >
                    {(sec) => (
                      <View testID={`extension-settings-${sec().id}`} class="gap-2 rounded-xl border border-border p-4">
                        <Text class="text-sm font-semibold text-foreground">
                          {resolveLocalizedLabel(sec().title, appLocale())}
                        </Text>
                        <If when={sec().description}>
                          <Text class="text-xs text-muted-foreground">
                            {resolveLocalizedLabel(sec().description!, appLocale())}
                          </Text>
                        </If>
                        <ExtensionBoundary
                          extensionId={sec().extensionId}
                          slot={`settings:${sec().id}`}
                          render={() =>
                            sec().render({
                              api: props.uiExtensions!.apiFor(sec().extensionId),
                              extensionId: sec().extensionId,
                            })
                          }
                        />
                      </View>
                    )}
                  </Each>
                </View>
              </If>
              <If when={Object.values(props.logs?.() ?? {}).some((logs) => logs.length > 0)}>
                <View class="gap-1 rounded-(--radius) border border-border p-3">
                  <Text class="text-xs font-medium text-foreground">{t("settings.plugins.diagnostics.logs")}</Text>
                  <Each of={Object.values(props.logs?.() ?? {}).flatMap((logs) => logs.slice(-1))} key={(item) => JSON.stringify(item)}>
                    {(item) => <Text style={{ userSelect: "text", numberOfLines: 3 }} class="font-mono text-[10px] text-muted-foreground">{JSON.stringify(item()).slice(0, 500)}</Text>}
                  </Each>
                </View>
              </If>
            </View>
          </If>
        </View>
      </Scroll>
      <If when={props.section === "plugins" && manualInstallOpen()}>
        <Dialog
          open
          animation="fade"
          backdropClass="bg-popover/80"
          backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
          onOpenChange={({ open }) => {
            if (!open) closeManualInstall();
          }}
          testID="plugin-manual-install-dialog"
          class="mx-auto mt-[72px] w-[520px] max-w-[92%] overflow-hidden rounded-xl border border-border bg-popover/95 shadow-xl"
          style={FLOATING_GLASS_STYLE}
        >
          <View class="flex-row items-center justify-between gap-2 border-b border-border/70 px-5 py-3.5">
            <View class="flex-row items-center gap-2">
              <Icon name="package" size={16} color={token("primary")} />
              <Text class="text-base font-semibold text-foreground">{t("settings.plugins.signed.title")}</Text>
            </View>
            <Button
              testID="plugin-manual-install-close"
              accessibilityLabel={t("common.close")}
              disabled={installing()}
              class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-accent disabled:opacity-40"
              onPress={closeManualInstall}
            >
              <Icon name="x" size={14} color={token("muted-foreground")} />
            </Button>
          </View>
          <View class="gap-4 px-5 py-4">
            <Text class="text-xs leading-5 text-muted-foreground">
              {t("settings.plugins.signed.description")}
            </Text>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">
                {t("settings.plugins.signed.package_label")}
              </Text>
              <View class="flex-row items-center gap-2">
                <Input
                  testID="plugin-package-path"
                  value={packagePath()}
                  onChange={({ value: text }) => {
                    packagePath.set(text);
                    if (pickedPackage() && text !== pickedPackage()!.name) {
                      pickedPackage.set(null);
                    }
                    if (installError()) installError.set("");
                  }}
                  placeholder={t("settings.plugins.signed.package_path")}
                  class="min-w-0 flex-1 rounded-(--radius) border border-input bg-background px-3 py-2 font-mono text-sm text-foreground selection:bg-foreground placeholder:text-muted-foreground"
                />
                <Button
                  testID="plugin-package-browse"
                  disabled={installing()}
                  class="shrink-0 flex-row items-center gap-1.5 rounded-(--radius) border border-border px-3 py-2 hover:bg-accent disabled:opacity-40"
                  onPress={() => void pickInstallFile("package")}
                >
                  <Icon name="folder-open" size={14} color={token("foreground")} />
                  <Text class="text-xs text-foreground">{t("settings.plugins.signed.choose_file")}</Text>
                </Button>
              </View>
              <If when={pickedPackage()}>
                {(picked) => (
                  <Text testID="plugin-package-picked" class="text-[11px] text-muted-foreground">
                    {t("settings.plugins.signed.selected_hint", { name: picked().name })}
                  </Text>
                )}
              </If>
            </View>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">
                {t("settings.plugins.signed.root_label")}
              </Text>
              <View class="flex-row items-center gap-2">
                <Input
                  testID="plugin-root-path"
                  value={rootPath()}
                  onChange={({ value: text }) => {
                    rootPath.set(text);
                    if (pickedRoot() && text !== pickedRoot()!.name) {
                      pickedRoot.set(null);
                    }
                    if (installError()) installError.set("");
                  }}
                  placeholder={t("settings.plugins.signed.root_path")}
                  class="min-w-0 flex-1 rounded-(--radius) border border-input bg-background px-3 py-2 font-mono text-sm text-foreground selection:bg-foreground placeholder:text-muted-foreground"
                />
                <Button
                  testID="plugin-root-browse"
                  disabled={installing()}
                  class="shrink-0 flex-row items-center gap-1.5 rounded-(--radius) border border-border px-3 py-2 hover:bg-accent disabled:opacity-40"
                  onPress={() => void pickInstallFile("root")}
                >
                  <Icon name="folder-open" size={14} color={token("foreground")} />
                  <Text class="text-xs text-foreground">{t("settings.plugins.signed.choose_file")}</Text>
                </Button>
              </View>
              <If when={pickedRoot()}>
                {(picked) => (
                  <Text testID="plugin-root-picked" class="text-[11px] text-muted-foreground">
                    {t("settings.plugins.signed.selected_hint", { name: picked().name })}
                  </Text>
                )}
              </If>
            </View>
            <If when={installError().length > 0}>
              <Text testID="plugin-install-error" style={{ userSelect: "text" }} class="rounded-(--radius) bg-destructive/10 px-3 py-2 text-xs leading-5 text-destructive">
                {installError()}
              </Text>
            </If>
          </View>
          <View class="flex-row items-center justify-end gap-2 border-t border-border px-5 py-3.5">
            <Button
              testID="plugin-install-cancel"
              disabled={installing()}
              class="rounded-(--radius) border border-border px-3 py-1.5 hover:bg-accent disabled:opacity-40"
              onPress={closeManualInstall}
            >
              <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
            </Button>
            <Button
              testID="plugin-install"
              disabled={!canSubmitManualInstall()}
              class="rounded-(--radius) bg-primary px-4 py-1.5 hover:opacity-90 disabled:opacity-40"
              onPress={() => void submitManualInstall()}
            >
              <Text class="text-xs font-medium text-primary-foreground">
                {installing() ? t("settings.plugins.signed.verifying") : t("settings.plugins.signed.verify")}
              </Text>
            </Button>
          </View>
        </Dialog>
      </If>
    </View>
  );
}
