import { Image, Scroll, Text, View, computed, effect, signal, token } from "nsh";
import { Button, Switch } from "nsh/base";
import { AppSettings } from "nsh/mobile";
import { t, type LanguagePreference, type MessageKey, type PluginPackageInfo, type ProviderBillingMode, type TurnFoldMode } from "../../../../packages/client-core";
import type { UiInstalledExtension } from "../../../../packages/client-core/plugins/ui-extensions";
import { Icon } from "../components/icon";
import { ActivityOrb } from "../components/activity-orb";
import { FontPickerSheet, type MobileFontTarget } from "../components/font-picker-sheet";
import { MotionPickerSheet } from "../components/motion-picker-sheet";
import { ThemePickerSheet, ThemeSwatchDots } from "../components/theme-picker-sheet";
import {
  SectionCard,
  SectionHeader,
  SegmentedControl,
  connectionStatusColor,
  connectionStatusLabel,
} from "../components/ui";
import type { AppearancePreference, MobileAppController } from "../connection";

export function SettingsScreen(props: {
  controller: MobileAppController;
  onAddConnection: () => void;
}) {
  const { controller } = props;
  const { store } = controller;
  const canOpenSystemSettings = signal(false);
  const themePickerOpen = signal(false);
  const motionPickerOpen = signal(false);
  const fontPickerTarget = signal<MobileFontTarget | null>(null);
  const pendingUninstallId = signal<string | null>(null);
  const uninstallNotice = signal("");
  void AppSettings.available().then((ok) => canOpenSystemSettings.set(ok)).catch(() => {});

  const fetchMobileUsage = () => {
    const now = new Date();
    const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
    void store.fetchUsageReport({
      range_start_ms: Math.max(0, startOfToday - 29 * 86_400_000),
    });
  };

  effect(() => {
    if (store.connectionState() === "connected" && !store.usageReport() && !store.usageLoading()) {
      queueMicrotask(() => fetchMobileUsage());
    }
  });

  const fmtTokens = (value: number): string => {
    if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(2)}M`;
    if (value >= 1_000) return `${(value / 1_000).toFixed(1)}K`;
    return String(Math.round(value));
  };

  const fmtUsd = (value: number): string => {
    if (!Number.isFinite(value) || value <= 0) return "$0.00";
    if (value < 0.01) return `$${value.toFixed(4)}`;
    return `$${value.toFixed(2)}`;
  };

  const billingLabel = (mode: ProviderBillingMode): string => {
    if (mode === "plan") return t("settings.usage.billing_badge.plan");
    if (mode === "free") return t("settings.usage.billing_badge.free");
    return t("settings.usage.billing_badge.api");
  };

  const prettyPluginName = (id: string): string => {
    const leaf = id.split(".").filter(Boolean).pop() ?? id;
    return leaf
      .split(/[-_]+/)
      .filter(Boolean)
      .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
      .join(" ");
  };

  const unifiedPlugins = computed(() => {
    const rawBackendList = store.pluginPackages();
    const backendById = new Map<string, PluginPackageInfo>();
    for (const pkg of rawBackendList) {
      const existing = backendById.get(pkg.id);
      if (!existing || (pkg.enabled && !existing.enabled)) {
        backendById.set(pkg.id, pkg);
      }
    }
    const backendList = Array.from(backendById.values());
    const uiList = controller.uiExtensions.installed();
    const uiById = new Map<string, UiInstalledExtension>();
    for (const ext of uiList) uiById.set(ext.id, ext);
    const consumed = new Set<string>();
    const merged: {
      id: string;
      name: string;
      version: string;
      kind: "backend" | "ui" | "hybrid";
      backend?: PluginPackageInfo;
      ui?: UiInstalledExtension;
    }[] = [];

    for (const pkg of backendList) {
      const pairedId = pkg.ui_extensions?.mobile?.id ?? pkg.id;
      const ui = uiById.get(pairedId);
      if (ui) consumed.add(ui.id);
      merged.push({
        id: pkg.id,
        name: pkg.name,
        version: pkg.version,
        kind: pkg.ui_extensions?.mobile || ui ? "hybrid" : "backend",
        backend: pkg,
        ui,
      });
    }

    for (const ext of uiList) {
      if (consumed.has(ext.id)) continue;
      merged.push({
        id: ext.id,
        name: ext.name || prettyPluginName(ext.id),
        version: ext.version,
        kind: "ui",
        ui: ext,
      });
    }

    merged.sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id));
    return merged;
  });

  const targetKindLabel = (): string => {
    const target = controller.activeTarget();
    if (!target) return "";
    if (target.kind === "remote") return t("mobile.settings.transport_relay");
    if (target.kind === "lan") return t("mobile.settings.transport_lan");
    return "Local";
  };

  return (
    <View testID="mobile-settings-screen" class="flex-1 bg-background">
      <Scroll class="flex-1">
        <View class="gap-4 px-4 py-4">
          {/* Active Connection */}
          <SectionCard>
            <SectionHeader
              icon="wifi"
              title={t("mobile.settings.connection_section")}
              right={(
                <Button
                  testID="mobile-settings-add-conn"
                  class="flex-row items-center gap-1 rounded-full bg-primary px-3 py-1.5"
                  onPress={() => {
                    controller.hapticSelect();
                    props.onAddConnection();
                  }}
                >
                  <Icon name="plus" size={12} color={token("primary-foreground")} />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {t("mobile.connect.add_connection")}
                  </Text>
                </Button>
              )}
            />
            <If when={Boolean(controller.activeTarget())}>
              <View class="gap-3 rounded-xl border border-border/60 bg-background/70 p-3.5">
                <View class="flex-row items-center justify-between gap-2">
                  <View class="min-w-0 flex-1 flex-row items-center gap-2">
                    <View
                      class="h-2.5 w-2.5 shrink-0 rounded-full"
                      style={{ backgroundColor: connectionStatusColor(store.connectionState()) }}
                    />
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-semibold text-foreground">
                      {controller.activeDeviceLabel()}
                    </Text>
                  </View>
                  <View class="rounded-full bg-muted px-2 py-0.5">
                    <Text class="text-[10px] font-medium text-muted-foreground">{targetKindLabel()}</Text>
                  </View>
                </View>
                <Text testID="mobile-settings-conn-status" class="text-xs text-muted-foreground">
                  {connectionStatusLabel(store.connectionState())}
                </Text>
                <View class="flex-row gap-2">
                  <Button
                    testID="mobile-settings-reconnect"
                    class="flex-1 flex-row items-center justify-center gap-1.5 rounded-xl border border-border bg-card py-2"
                    onPress={() => {
                      controller.hapticSelect();
                      void store.reconnectNow();
                    }}
                  >
                    <Icon name="refresh-cw" size={13} color={token("foreground")} />
                    <Text class="text-xs font-medium text-foreground">{t("mobile.status.reconnect")}</Text>
                  </Button>
                  <Button
                    testID="mobile-settings-disconnect"
                    class="flex-1 items-center justify-center rounded-xl border border-destructive/40 bg-destructive/5 py-2"
                    onPress={() => {
                      controller.hapticNotify("warning");
                      void controller.disconnect();
                    }}
                  >
                    <Text class="text-xs font-medium text-destructive">{t("mobile.settings.disconnect")}</Text>
                  </Button>
                </View>
              </View>
            </If>
          </SectionCard>

          {/* Usage Overview (30D) */}
          <If when={store.connectionState() === "connected"}>
            <SectionCard>
              <SectionHeader
                icon="activity"
                title={t("settings.usage.mobile.section_title")}
                right={(
                  <Button
                    testID="mobile-settings-usage-refresh"
                    disabled={store.usageLoading()}
                    class="flex-row items-center gap-1 rounded-full border border-border bg-card px-2.5 py-1 disabled:opacity-50"
                    onPress={() => {
                      controller.hapticSelect();
                      fetchMobileUsage();
                    }}
                  >
                    <Icon name="refresh-cw" size={11} class={store.usageLoading() ? "animate-spin" : undefined} color={token("foreground")} />
                    <Text class="text-[11px] font-medium text-foreground">{t("settings.usage.mobile.refresh")}</Text>
                  </Button>
                )}
              />
              <If when={!store.usageReport() || store.usageReport()!.summary.range_tokens === 0}>
                <Text class="text-xs text-muted-foreground">{t("settings.usage.mobile.empty")}</Text>
              </If>
              <If when={Boolean(store.usageReport() && store.usageReport()!.summary.range_tokens > 0)}>
                <View testID="mobile-settings-usage-summary" class="gap-2.5">
                  <View class="flex-row gap-2">
                    <View class="flex-1 gap-0.5 rounded-xl border border-border/60 bg-background/70 p-2.5">
                      <Text class="text-[10px] text-muted-foreground">{t("settings.usage.kpi.tokens")}</Text>
                      <Text class="font-mono text-sm font-semibold text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                        {fmtTokens(store.usageReport()!.summary.range_tokens)}
                      </Text>
                    </View>
                    <View class="flex-1 gap-0.5 rounded-xl border border-border/60 bg-background/70 p-2.5">
                      <Text class="text-[10px] text-muted-foreground">{t("settings.usage.kpi.cache_hit")}</Text>
                      <Text class="font-mono text-sm font-semibold text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                        {`${Math.round(store.usageReport()!.summary.cache_hit_rate * 1000) / 10}%`}
                      </Text>
                    </View>
                  </View>
                  <View class="flex-row gap-2">
                    <View class="flex-1 gap-0.5 rounded-xl border border-border/60 bg-background/70 p-2.5">
                      <Text class="text-[10px] text-muted-foreground">{t("settings.usage.kpi.api_spend")}</Text>
                      <Text class="font-mono text-sm font-semibold text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                        {fmtUsd(store.usageReport()!.summary.api_estimated_usd)}
                      </Text>
                    </View>
                    <View class="flex-1 gap-0.5 rounded-xl border border-border/60 bg-background/70 p-2.5">
                      <Text class="text-[10px] text-muted-foreground">{t("settings.usage.kpi.plan_value")}</Text>
                      <Text class="font-mono text-sm font-semibold" style={{ color: token("primary"), fontVariant: ["tabular-nums"] }}>
                        {fmtUsd(store.usageReport()!.summary.plan_equivalent_usd)}
                      </Text>
                    </View>
                  </View>
                  <If when={store.usageReport()!.by_provider.length > 0}>
                    <View class="gap-1.5 pt-1">
                      <Each of={store.usageReport()!.by_provider.slice(0, 3)} key={(row) => row.provider}>
                        {(row) => (
                          <View class="flex-row items-center gap-2 rounded-lg border border-border/50 bg-background/50 px-2.5 py-2">
                            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-medium text-foreground">
                              {row().provider}
                            </Text>
                            <View class={`rounded px-1.5 py-0.5 ${row().billing_mode === "plan" ? "bg-primary/15" : "bg-muted"}`}>
                              <Text
                                class="text-[10px] font-medium text-muted-foreground"
                                style={row().billing_mode === "plan" ? { color: token("primary") } : undefined}
                              >
                                {billingLabel(row().billing_mode)}
                              </Text>
                            </View>
                            <Text class="font-mono text-xs font-semibold text-foreground" style={{ fontVariant: ["tabular-nums"] }}>
                              {fmtTokens(row().tokens)}
                            </Text>
                          </View>
                        )}
                      </Each>
                    </View>
                  </If>
                </View>
              </If>
            </SectionCard>
          </If>

          {/* Relay Devices */}
          <If when={Boolean(controller.relaySession())}>
            <SectionCard>
              <SectionHeader
                icon="monitor"
                title={t("mobile.settings.relay_devices")}
                count={controller.relayDevices().length}
                right={(
                  <Button
                    class="rounded-full border border-destructive/40 px-2.5 py-1"
                    onPress={() => {
                      controller.hapticNotify("warning");
                      void controller.signOutRelay();
                    }}
                  >
                    <Text class="text-[11px] font-medium text-destructive">{t("mobile.settings.sign_out_relay")}</Text>
                  </Button>
                )}
              />
              <If when={Boolean(controller.relaySession()?.username)}>
                <View class="flex-row items-center gap-2.5 rounded-xl border border-border/60 bg-background/60 px-3 py-2">
                  <If when={Boolean(controller.relaySession()?.avatarUrl)}>
                    <View class="h-8 w-8 shrink-0 overflow-hidden rounded-full border border-border bg-muted">
                      <Image
                        src={controller.relaySession()!.avatarUrl!}
                        style={{ objectFit: "cover", width: 32, height: 32 }}
                      />
                    </View>
                  </If>
                  <If when={!controller.relaySession()?.avatarUrl}>
                    <View class="h-8 w-8 shrink-0 items-center justify-center rounded-full border border-border bg-muted">
                      <Text class="text-xs font-semibold text-foreground">
                        {(controller.relaySession()?.displayName || controller.relaySession()?.username || "?").slice(0, 2).toUpperCase()}
                      </Text>
                    </View>
                  </If>
                  <View class="min-w-0 flex-1">
                    <Text style={{ numberOfLines: 1 }} class="text-xs font-semibold text-foreground">
                      {controller.relaySession()?.displayName || controller.relaySession()?.username || ""}
                    </Text>
                    <If when={Boolean(controller.relaySession()?.displayName && controller.relaySession()?.displayName !== controller.relaySession()?.username)}>
                      <Text style={{ numberOfLines: 1 }} class="font-mono text-[11px] text-muted-foreground">
                        {`@${controller.relaySession()?.username ?? ""}`}
                      </Text>
                    </If>
                  </View>
                </View>
              </If>
              <View class="gap-2">
                <Each of={controller.relayDevices()} key={(d) => d.device_id}>
                  {(device) => {
                    const isActive = () =>
                      controller.activeTarget()?.kind === "remote"
                      && (controller.activeTarget() as { deviceId?: string })?.deviceId === device().device_id;
                    return (
                      <Button
                        disabled={!device().online}
                        class={isActive()
                          ? "flex-row items-center justify-between rounded-xl border border-primary bg-primary/10 px-3 py-2.5 disabled:opacity-40"
                          : "flex-row items-center justify-between rounded-xl border border-border/70 bg-background px-3 py-2.5 disabled:opacity-40"}
                        onPress={() => {
                          controller.hapticSelect();
                          void controller.connectRelayDevice(device());
                        }}
                      >
                        <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
                          <Icon
                            name={device().online ? "wifi" : "wifi-off"}
                            size={15}
                            color={device().online ? token("success") : token("muted-foreground")}
                          />
                          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-medium text-foreground">
                            {device().name}
                          </Text>
                        </View>
                        <If when={isActive()}>
                          <Icon name="check" size={15} color={token("primary")} />
                        </If>
                        <If when={!isActive()}>
                          <Icon name="chevron-right" size={15} color={token("muted-foreground")} />
                        </If>
                      </Button>
                    );
                  }}
                </Each>
              </View>
            </SectionCard>
          </If>

          {/* Saved LAN Hosts */}
          <If when={controller.lanHosts().length > 0}>
            <SectionCard>
              <SectionHeader
                icon="smartphone"
                title={t("mobile.settings.lan_hosts")}
                count={controller.lanHosts().length}
              />
              <View class="gap-2">
                <Each of={controller.lanHosts()} key={(h) => h.id}>
                  {(host) => (
                    <View class="flex-row items-center justify-between gap-2 rounded-xl border border-border/70 bg-background px-3 py-2.5">
                      <Button
                        class="min-w-0 flex-1 gap-0.5"
                        onPress={() => {
                          controller.hapticSelect();
                          void controller.connectLanHost({ url: host().url, token: host().token, name: host().name });
                        }}
                      >
                        <Text style={{ numberOfLines: 1 }} class="text-sm font-medium text-foreground">
                          {host().name}
                        </Text>
                        <Text style={{ numberOfLines: 1 }} class="font-mono text-[11px] text-muted-foreground">
                          {host().url}
                        </Text>
                      </Button>
                      <Button
                        class="rounded-lg border border-destructive/40 px-2.5 py-1"
                        onPress={() => {
                          controller.hapticNotify("warning");
                          controller.removeLanHost(host().id);
                        }}
                      >
                        <Text class="text-xs text-destructive">{t("mobile.settings.remove")}</Text>
                      </Button>
                    </View>
                  )}
                </Each>
              </View>
            </SectionCard>
          </If>

          {/* Appearance & Color Theme */}
          <SectionCard>
            <SectionHeader icon="palette" title={t("mobile.settings.appearance")} />
            <SegmentedControl<AppearancePreference>
              options={[
                { id: "system", label: t("mobile.settings.theme_system"), icon: "monitor", testID: "mobile-theme-system" },
                { id: "light", label: t("mobile.settings.theme_light"), icon: "sun", testID: "mobile-theme-light" },
                { id: "dark", label: t("mobile.settings.theme_dark"), icon: "moon", testID: "mobile-theme-dark" },
              ]}
              value={controller.appearance}
              onChange={(mode) => {
                controller.hapticSelect();
                controller.applyAppearance(mode);
              }}
            />

            {/* Color Theme Preset Trigger Row */}
            <Button
              testID="mobile-settings-theme-trigger"
              class="flex-row items-center justify-between gap-3 rounded-xl border border-border/70 bg-background px-3.5 py-3"
              onPress={() => {
                controller.hapticSelect();
                themePickerOpen.set(true);
              }}
            >
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-xs text-muted-foreground">{t("mobile.settings.theme_preset")}</Text>
                <Text testID="mobile-settings-active-theme-name" class="text-sm font-semibold text-foreground">
                  {controller.activeTheme().name}
                </Text>
              </View>
              <View class="flex-row items-center gap-2">
                <ThemeSwatchDots theme={() => controller.activeTheme()} />
                <Icon name="chevron-right" size={16} color={token("muted-foreground")} />
              </View>
            </Button>

            {/* Local System Font Pickers (nsh-fonts) */}
            <View class="flex-row gap-2">
              <Button
                testID="mobile-settings-ui-font-trigger"
                class="min-w-0 flex-1 flex-row items-center justify-between gap-2 rounded-xl border border-border/70 bg-background px-3 py-2.5"
                onPress={() => {
                  controller.hapticSelect();
                  controller.loadSystemFonts();
                  fontPickerTarget.set("ui");
                }}
              >
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-[11px] text-muted-foreground">{t("settings.appearance.fonts.ui")}</Text>
                  <Text style={{ numberOfLines: 1 }} class="text-xs font-medium text-foreground">
                    {controller.uiFont() ?? t("settings.appearance.fonts.system_default")}
                  </Text>
                </View>
                <Icon name="chevron-right" size={14} color={token("muted-foreground")} />
              </Button>
              <Button
                testID="mobile-settings-mono-font-trigger"
                class="min-w-0 flex-1 flex-row items-center justify-between gap-2 rounded-xl border border-border/70 bg-background px-3 py-2.5"
                onPress={() => {
                  controller.hapticSelect();
                  controller.loadSystemFonts();
                  fontPickerTarget.set("mono");
                }}
              >
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-[11px] text-muted-foreground">{t("settings.appearance.fonts.mono")}</Text>
                  <Text style={{ numberOfLines: 1 }} class="text-xs font-medium text-foreground">
                    {controller.monoFont() ?? t("settings.appearance.fonts.system_default")}
                  </Text>
                </View>
                <Icon name="chevron-right" size={14} color={token("muted-foreground")} />
              </Button>
            </View>

            {/* Activity Motion & Border Beam Trigger Row */}
            <Button
              testID="mobile-settings-motion-trigger"
              class="flex-row items-center justify-between gap-3 rounded-xl border border-border/70 bg-background px-3.5 py-2.5"
              onPress={() => {
                controller.hapticSelect();
                motionPickerOpen.set(true);
              }}
            >
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-[11px] text-muted-foreground">{t("settings.appearance.activity_motion.title")}</Text>
                <Text style={{ numberOfLines: 1 }} class="text-xs font-medium text-foreground">
                  {controller.borderBeam() === "off"
                    ? t(`settings.appearance.activity_motion.orb.${controller.orbStyle()}` as MessageKey)
                    : `${t(`settings.appearance.activity_motion.orb.${controller.orbStyle()}` as MessageKey)} · ${t(`settings.appearance.activity_motion.beam.${controller.borderBeam()}` as MessageKey)}`}
                </Text>
              </View>
              <View class="flex-row items-center gap-2">
                <ActivityOrb variant="solving" size={20} controller={controller} phase={0.6} />
                <Icon name="chevron-right" size={14} color={token("muted-foreground")} />
              </View>
            </Button>

            {/* Turn Process Display Mode */}
            <View class="gap-1.5 pt-1">
              <Text class="text-xs font-medium text-muted-foreground">{t("mobile.settings.turn_fold")}</Text>
              <SegmentedControl<TurnFoldMode>
                options={[
                  { id: "compact", label: t("mobile.settings.turn_fold_compact"), testID: "mobile-turn-fold-compact" },
                  { id: "timeline", label: t("mobile.settings.turn_fold_timeline"), testID: "mobile-turn-fold-timeline" },
                ]}
                value={controller.turnFoldMode}
                onChange={(mode) => {
                  controller.hapticSelect();
                  controller.setTurnFoldMode(mode);
                }}
              />
            </View>
          </SectionCard>

          {/* Language */}
          <SectionCard>
            <SectionHeader icon="globe" title={t("mobile.settings.language")} />
            <SegmentedControl<LanguagePreference>
              options={[
                { id: "system", label: t("mobile.settings.lang_system"), testID: "mobile-lang-system" },
                { id: "zh-CN", label: "简体中文", testID: "mobile-lang-zh-CN" },
                { id: "en", label: "English", testID: "mobile-lang-en" },
              ]}
              value={controller.language}
              onChange={(lang) => {
                controller.hapticSelect();
                controller.applyLanguage(lang);
              }}
            />
          </SectionCard>

          {/* Haptics & OS Settings */}
          <SectionCard>
            <View class="flex-row items-center justify-between gap-3">
              <Button
                class="min-w-0 flex-1 flex-row items-center gap-2.5"
                onPress={() => controller.setHapticsEnabled(!controller.hapticsEnabled())}
              >
                <Icon name="vibrate" size={15} color={token("muted-foreground")} />
                <Text class="text-left text-sm font-medium text-foreground">{t("mobile.settings.haptics")}</Text>
              </Button>
              <Switch
                testID="mobile-haptics-switch"
                accessibilityLabel={t("mobile.settings.haptics")}
                checked={controller.hapticsEnabled()}
                hitSlop={10}
                trackClass="h-6 w-11 shrink-0 rounded-full bg-muted transition-colors checked:bg-primary motion-reduce:transition-none"
                thumbClass="size-6 translate-x-0 scale-[0.8333] rounded-full bg-background shadow-sm transition-transform checked:translate-x-5 motion-reduce:transition-none"
                onChange={({ checked }) => controller.setHapticsEnabled(checked)}
              />
            </View>
            <If when={canOpenSystemSettings()}>
              <Button
                class="flex-row items-center justify-center gap-2 rounded-xl border border-border/80 bg-background py-2.5"
                onPress={() => void AppSettings.open()}
              >
                <Icon name="settings-2" size={14} color={token("foreground")} />
                <Text class="text-xs font-medium text-foreground">{t("mobile.settings.system_settings")}</Text>
              </Button>
            </If>
          </SectionCard>

          {/* Installed Plugins (unified backend + mobile UI) */}
          <If when={unifiedPlugins().length > 0}>
            <SectionCard>
              <SectionHeader icon="package" title={t("settings.plugins.installed.title")} />
              <If when={Boolean(uninstallNotice())}>
                <Text class="text-xs text-muted-foreground">{uninstallNotice()}</Text>
              </If>
              <View class="gap-2">
                <Each of={unifiedPlugins()} key={(item) => item.id}>
                  {(item) => {
                    const enabled = () => {
                      const b = item().backend;
                      const ui = item().ui;
                      if (b && ui) return b.enabled && ui.enabled;
                      if (b) return b.enabled;
                      return Boolean(ui?.enabled);
                    };
                    const confirming = () => pendingUninstallId() === item().id;
                    return (
                      <View
                        testID={`mobile-ui-ext-${item().id}`}
                        class="gap-2 rounded-xl border border-border/70 bg-background px-3 py-2.5"
                      >
                        <View class="flex-row items-center justify-between gap-2">
                          <View class="min-w-0 flex-1 gap-0.5">
                            <View class="flex-row items-center gap-1.5">
                              <Text style={{ numberOfLines: 1 }} class="text-xs font-semibold text-foreground">
                                {item().name}
                              </Text>
                              <Text class="rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                                {t(`ui_extensions.kind.${item().kind}` as MessageKey)}
                              </Text>
                            </View>
                            <Text style={{ numberOfLines: 1 }} class="font-mono text-[11px] text-muted-foreground">
                              {`${item().id} · v${item().version}`}
                            </Text>
                          </View>
                          <Switch
                            testID={`mobile-plugin-toggle-${item().id}`}
                            checked={enabled()}
                            accessibilityLabel={t(
                              enabled() ? "settings.plugins.toggle.disable" : "settings.plugins.toggle.enable",
                              { name: item().name },
                            )}
                            onChange={({ checked }) => {
                              const current = item();
                              if (current.backend && current.backend.enabled !== checked) {
                                store.setPluginEnabled(current.backend, checked);
                              }
                              if (current.ui && current.ui.enabled !== checked) {
                                controller.uiExtensions.setExtensionEnabled(current.ui.id, checked);
                              }
                            }}
                            trackClass="h-5 w-9 shrink-0 rounded-full bg-muted transition-colors checked:bg-primary motion-reduce:transition-none"
                            thumbClass="size-5 translate-x-0 scale-[0.8] rounded-full bg-background shadow-sm transition-transform checked:translate-x-4 motion-reduce:transition-none"
                          />
                          <Button
                            testID={`mobile-plugin-uninstall-${item().id}`}
                            class="rounded-lg px-2 py-1 active:bg-destructive/10"
                            onPress={() => pendingUninstallId.set(confirming() ? null : item().id)}
                          >
                            <Text class="text-[11px] text-destructive">
                              {t("settings.plugins.uninstall.action")}
                            </Text>
                          </Button>
                        </View>
                        <If when={confirming()}>
                          <View class="flex-row items-center justify-between gap-2 rounded-lg bg-destructive/10 px-2.5 py-2">
                            <Text class="min-w-0 flex-1 text-[11px] text-foreground">
                              {t("settings.plugins.uninstall.confirm", { name: item().name })}
                            </Text>
                            <Button
                              testID={`mobile-plugin-uninstall-confirm-${item().id}`}
                              class="rounded-md bg-destructive px-2.5 py-1"
                              onPress={() => {
                                const current = item();
                                pendingUninstallId.set(null);
                                void (async () => {
                                  if (current.backend) {
                                    store.uninstallPlugin(current.backend);
                                  }
                                  if (current.ui) {
                                    const res = await controller.uiExtensions.uninstallExtension(current.ui.id);
                                    if (res.restartRecommended) {
                                      uninstallNotice.set(t("ui_extensions.uninstalled_restart"));
                                    }
                                  }
                                })();
                              }}
                            >
                              <Text class="text-[11px] font-medium text-background">
                                {t("settings.plugins.uninstall.confirm_action")}
                              </Text>
                            </Button>
                          </View>
                        </If>
                      </View>
                    );
                  }}
                </Each>
              </View>
            </SectionCard>
          </If>
        </View>
      </Scroll>

      <ThemePickerSheet
        controller={controller}
        open={themePickerOpen}
        onClose={() => themePickerOpen.set(false)}
      />

      <FontPickerSheet
        controller={controller}
        target={fontPickerTarget}
        onClose={() => fontPickerTarget.set(null)}
      />

      <MotionPickerSheet
        controller={controller}
        open={motionPickerOpen}
        onClose={() => motionPickerOpen.set(false)}
      />
    </View>
  );
}
