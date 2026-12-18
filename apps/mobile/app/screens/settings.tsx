import { Image, Scroll, Text, View, signal, token } from "nsh";
import { Button, Switch } from "nsh/base";
import { AppSettings } from "nsh/mobile";
import { t, type LanguagePreference } from "../../../../packages/client-core";
import { Icon } from "../components/icon";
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
  void AppSettings.available().then((ok) => canOpenSystemSettings.set(ok)).catch(() => {});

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
                trackClass="h-6 w-11 shrink-0 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                thumbClass="h-5 w-5 rounded-full bg-background shadow-sm transition-transform checked:translate-x-5"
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

          {/* Native UI Extensions (NSH) */}
          <If when={controller.uiExtensions.installed().length > 0}>
            <SectionCard>
              <SectionHeader icon="package" title={t("ui_extensions.installed.title")} />
              <View class="gap-2">
                <Each of={controller.uiExtensions.installed()} key={(ext) => ext.id}>
                  {(ext) => (
                    <View
                      testID={`mobile-ui-ext-${ext().id}`}
                      class="flex-row items-center justify-between gap-2 rounded-xl border border-border/70 bg-background px-3 py-2"
                    >
                      <View class="min-w-0 flex-1 gap-0.5">
                        <Text style={{ numberOfLines: 1 }} class="text-xs font-semibold text-foreground">
                          {ext().id}
                        </Text>
                        <Text style={{ numberOfLines: 1 }} class="text-[11px] text-muted-foreground">
                          {`v${ext().version} (#${ext().build}) · API ${ext().api}`}
                        </Text>
                      </View>
                      <Text class="rounded-full bg-muted px-2 py-0.5 font-mono text-[10px] text-muted-foreground">
                        {ext().state}
                      </Text>
                    </View>
                  )}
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
    </View>
  );
}
