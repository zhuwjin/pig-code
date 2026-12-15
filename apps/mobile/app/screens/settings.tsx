import { Scroll, Text, View, signal, token } from "nsh";
import { Button, Switch } from "nsh/base";
import { AppSettings } from "nsh/mobile";
import { t, type LanguagePreference } from "../../../../packages/client-core";
import { Icon } from "../components/icon";
import type { AppearancePreference, MobileAppController } from "../connection";

export function SettingsScreen(props: {
  controller: MobileAppController;
  onAddConnection: () => void;
}) {
  const { controller } = props;
  const { store } = controller;
  const canOpenSystemSettings = signal(false);
  void AppSettings.available().then((ok) => canOpenSystemSettings.set(ok)).catch(() => {});

  const appearanceOptions: { id: AppearancePreference; label: string }[] = [
    { id: "system", label: t("mobile.settings.theme_system") },
    { id: "light", label: t("mobile.settings.theme_light") },
    { id: "dark", label: t("mobile.settings.theme_dark") },
  ];

  const languageOptions: { id: LanguagePreference; label: string }[] = [
    { id: "system", label: t("mobile.settings.lang_system") },
    { id: "zh-CN", label: "简体中文" },
    { id: "en", label: "English" },
  ];

  return (
    <View testID="mobile-settings-screen" class="flex-1 bg-background">
      <Scroll class="flex-1">
        <View class="gap-5 px-4 py-4">
          {/* Active Connection */}
          <View class="gap-3 rounded-2xl border border-border bg-card p-4">
            <View class="flex-row items-center justify-between">
              <Text class="text-sm font-semibold text-foreground">{t("mobile.settings.connection_section")}</Text>
              <Button
                testID="mobile-settings-add-conn"
                class="rounded-lg bg-primary px-3 py-1.5"
                onPress={props.onAddConnection}
              >
                <Text class="text-xs font-medium text-primary-foreground">{t("mobile.connect.add_connection")}</Text>
              </Button>
            </View>
            <If when={Boolean(controller.activeTarget())}>
              <View class="gap-2 rounded-xl bg-muted/40 p-3">
                <Text class="text-sm font-medium text-foreground">{controller.activeDeviceLabel()}</Text>
                <Text class="text-xs text-muted-foreground">{store.connectionState()}</Text>
                <View class="flex-row gap-2 pt-1">
                  <Button
                    testID="mobile-settings-reconnect"
                    class="rounded-lg border border-border bg-background px-3 py-1.5"
                    onPress={() => void store.reconnectNow()}
                  >
                    <Text class="text-xs text-foreground">{t("mobile.status.reconnect")}</Text>
                  </Button>
                  <Button
                    testID="mobile-settings-disconnect"
                    class="rounded-lg border border-destructive/40 px-3 py-1.5"
                    onPress={() => void controller.disconnect()}
                  >
                    <Text class="text-xs text-destructive">{t("mobile.settings.disconnect")}</Text>
                  </Button>
                </View>
              </View>
            </If>
          </View>

          {/* Relay Devices */}
          <If when={Boolean(controller.relaySession())}>
            <View class="gap-3 rounded-2xl border border-border bg-card p-4">
              <View class="flex-row items-center justify-between">
                <View>
                  <Text class="text-sm font-semibold text-foreground">{t("mobile.settings.relay_devices")}</Text>
                  <Text class="text-xs text-muted-foreground">{controller.relaySession()?.username ?? ""}</Text>
                </View>
                <Button
                  class="rounded-lg border border-destructive/40 px-2.5 py-1"
                  onPress={() => void controller.signOutRelay()}
                >
                  <Text class="text-xs text-destructive">{t("mobile.settings.sign_out_relay")}</Text>
                </Button>
              </View>
              <Each of={controller.relayDevices()} key={(d) => d.device_id}>
                {(device) => (
                  <Button
                    disabled={!device().online}
                    class="flex-row items-center justify-between rounded-xl border border-border bg-background px-3 py-2.5 disabled:opacity-40"
                    onPress={() => void controller.connectRelayDevice(device())}
                  >
                    <View class="flex-row items-center gap-2.5">
                      <Icon name={device().online ? "wifi" : "wifi-off"} size={15} color={device().online ? token("success") : token("muted-foreground")} />
                      <Text class="text-sm text-foreground">{device().name}</Text>
                    </View>
                    <Icon name="chevron-right" size={15} color={token("muted-foreground")} />
                  </Button>
                )}
              </Each>
            </View>
          </If>

          {/* Saved LAN Hosts */}
          <If when={controller.lanHosts().length > 0}>
            <View class="gap-3 rounded-2xl border border-border bg-card p-4">
              <Text class="text-sm font-semibold text-foreground">{t("mobile.settings.lan_hosts")}</Text>
              <Each of={controller.lanHosts()} key={(h) => h.id}>
                {(host) => (
                  <View class="flex-row items-center justify-between gap-2 rounded-xl border border-border bg-background px-3 py-2.5">
                    <Button
                      class="min-w-0 flex-1"
                      onPress={() => void controller.connectLanHost({ url: host().url, token: host().token, name: host().name })}
                    >
                      <Text class="truncate text-sm font-medium text-foreground">{host().name}</Text>
                      <Text class="truncate font-mono text-[11px] text-muted-foreground">{host().url}</Text>
                    </Button>
                    <Button
                      class="rounded-lg border border-destructive/40 px-2.5 py-1"
                      onPress={() => controller.removeLanHost(host().id)}
                    >
                      <Text class="text-xs text-destructive">{t("mobile.settings.remove")}</Text>
                    </Button>
                  </View>
                )}
              </Each>
            </View>
          </If>

          {/* Appearance */}
          <View class="gap-2.5 rounded-2xl border border-border bg-card p-4">
            <Text class="text-sm font-semibold text-foreground">{t("mobile.settings.appearance")}</Text>
            <View class="flex-row gap-2">
              <Each of={appearanceOptions} key={(opt) => opt.id}>
                {(opt) => (
                  <Button
                    testID={`mobile-theme-${opt().id}`}
                    class={controller.appearance() === opt().id
                      ? "flex-1 items-center rounded-xl border border-primary bg-primary/15 py-2"
                      : "flex-1 items-center rounded-xl border border-border bg-background py-2"}
                    onPress={() => {
                      controller.hapticSelect();
                      controller.applyAppearance(opt().id);
                    }}
                  >
                    <Text class={controller.appearance() === opt().id ? "text-xs font-medium text-primary" : "text-xs text-foreground"}>
                      {opt().label}
                    </Text>
                  </Button>
                )}
              </Each>
            </View>
          </View>

          {/* Language */}
          <View class="gap-2.5 rounded-2xl border border-border bg-card p-4">
            <Text class="text-sm font-semibold text-foreground">{t("mobile.settings.language")}</Text>
            <View class="flex-row gap-2">
              <Each of={languageOptions} key={(opt) => opt.id}>
                {(opt) => (
                  <Button
                    testID={`mobile-lang-${opt().id}`}
                    class={controller.language() === opt().id
                      ? "flex-1 items-center rounded-xl border border-primary bg-primary/15 py-2"
                      : "flex-1 items-center rounded-xl border border-border bg-background py-2"}
                    onPress={() => {
                      controller.hapticSelect();
                      controller.applyLanguage(opt().id);
                    }}
                  >
                    <Text class={controller.language() === opt().id ? "text-xs font-medium text-primary" : "text-xs text-foreground"}>
                      {opt().label}
                    </Text>
                  </Button>
                )}
              </Each>
            </View>
          </View>

          {/* Haptics & OS Settings */}
          <View class="gap-3 rounded-2xl border border-border bg-card p-4">
            <View class="flex-row items-center justify-between gap-3">
              <Button
                class="min-w-0 flex-1"
                onPress={() => controller.setHapticsEnabled(!controller.hapticsEnabled())}
              >
                <Text class="text-left text-sm text-foreground">{t("mobile.settings.haptics")}</Text>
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
                class="items-center rounded-xl border border-border py-2.5"
                onPress={() => void AppSettings.open()}
              >
                <Text class="text-xs font-medium text-foreground">{t("mobile.settings.system_settings")}</Text>
              </Button>
            </If>
          </View>
        </View>
      </Scroll>
    </View>
  );
}
