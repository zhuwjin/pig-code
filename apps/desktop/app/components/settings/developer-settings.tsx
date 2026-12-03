import { Scroll, Text, View, effect, signal } from "nsh";
import { Input, Switch } from "nsh/base";
import { t } from "../../i18n";
import type { BrowserMode } from "../../protocol";
import type { UiContext } from "../../ui-context";
import { Segmented } from "../segmented";

export function DeveloperSettings(props: UiContext) {
  const config = () => props.store.config();
  const showFps = () => config()?.developer?.show_fps ?? false;
  const sandboxEnabled = () => config()?.sandbox?.enabled ?? true;
  const sandboxStatus = () => {
    // Re-evaluate whenever config updates after SaveConfig.
    config();
    return props.store.sandboxStatus();
  };
  const browserMode = (): BrowserMode => config()?.browser?.mode ?? "headless";
  const cdpUrl = signal(config()?.browser?.cdp_url ?? "");
  const executable = signal(config()?.browser?.executable ?? "");

  effect(() => {
    cdpUrl.set(config()?.browser?.cdp_url ?? "");
  });
  effect(() => {
    executable.set(config()?.browser?.executable ?? "");
  });

  const saveCdpUrl = () => {
    const next = cdpUrl().trim() || null;
    const saved = config()?.browser?.cdp_url?.trim() || null;
    if (next !== saved) props.store.saveBrowserOptions({ cdp_url: next });
  };

  const saveExecutable = () => {
    const next = executable().trim() || null;
    const saved = config()?.browser?.executable?.trim() || null;
    if (next !== saved) props.store.saveBrowserOptions({ executable: next });
  };

  const browserModeOptions = () => [
    { value: "headless" as const, label: t("settings.developer.browser.mode_headless") },
    { value: "attach" as const, label: t("settings.developer.browser.mode_attach") },
    { value: "headed" as const, label: t("settings.developer.browser.mode_headed") },
  ];

  return (
    <View testID="developer-settings" class="relative min-w-0 flex-1 bg-background">
      <Scroll class="flex-1">
        <View class="w-full max-w-[960px] gap-6 p-6">
          <View class="gap-2 border-b border-border pb-4">
            <Text class="text-xl font-semibold text-foreground">{t("settings.developer.title")}</Text>
            <Text class="text-sm text-muted-foreground">{t("settings.developer.description")}</Text>
          </View>
          <View class="rounded-xl border border-border">
            <View class="flex-row items-center gap-4 border-b border-border p-4">
              <View class="min-w-0 flex-1 gap-1">
                <Text class="text-sm font-medium text-foreground">{t("settings.developer.sandbox.label")}</Text>
                <Text class="text-xs text-muted-foreground">{t("settings.developer.sandbox.description")}</Text>
                <If when={!sandboxEnabled()}>
                  <Text testID="developer-sandbox-status" class="text-xs text-destructive">
                    {t("settings.developer.sandbox.status_disabled")}
                  </Text>
                </If>
                <If when={sandboxEnabled() && sandboxStatus() !== null}>
                  <Text
                    testID="developer-sandbox-status"
                    class={sandboxStatus()!.supported ? "text-xs text-muted-foreground" : "text-xs text-destructive"}
                  >
                    {sandboxStatus()!.supported
                      ? t("settings.developer.sandbox.status_ready", { backend: sandboxStatus()!.backend })
                      : t("settings.developer.sandbox.status_unsupported", { backend: sandboxStatus()!.backend })}
                  </Text>
                </If>
              </View>
              <Switch
                testID="developer-sandbox-enabled"
                checked={sandboxEnabled()}
                disabled={!config()}
                accessibilityLabel={t("settings.developer.sandbox.label")}
                onChange={({ checked }) => props.store.saveSandboxOptions({ enabled: checked })}
                trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary disabled:opacity-40"
                thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
              />
            </View>
            <View class="flex-row items-center gap-4 p-4">
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-sm font-medium text-foreground">{t("settings.developer.show_fps.label")}</Text>
                <Text class="text-xs text-muted-foreground">{t("settings.developer.show_fps.description")}</Text>
              </View>
              <Switch
                testID="developer-show-fps"
                checked={showFps()}
                disabled={!config()}
                accessibilityLabel={t("settings.developer.show_fps.label")}
                onChange={({ checked }) => props.store.saveDeveloperOptions({ show_fps: checked })}
                trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary disabled:opacity-40"
                thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
              />
            </View>
          </View>
          <View testID="developer-browser-section" class="rounded-xl border border-border">
            <View class="gap-1 border-b border-border p-4">
              <Text class="text-sm font-medium text-foreground">{t("settings.developer.browser.title")}</Text>
              <Text class="text-xs text-muted-foreground">{t("settings.developer.browser.description")}</Text>
            </View>
            <View class="gap-4 p-4">
              <View class="flex-row items-center justify-between gap-4">
                <Text class="text-sm font-medium text-foreground">{t("settings.developer.browser.mode_label")}</Text>
                <Segmented
                  testID="developer-browser-mode"
                  options={browserModeOptions()}
                  value={browserMode()}
                  onChange={(mode) => props.store.saveBrowserOptions({ mode })}
                />
              </View>
              <If when={browserMode() === "attach"}>
                <View class="gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.developer.browser.cdp_url_label")}</Text>
                  <Input
                    testID="developer-browser-cdp-url"
                    value={cdpUrl()}
                    placeholder={t("settings.developer.browser.cdp_url_placeholder")}
                    onChange={({ value }) => cdpUrl.set(value)}
                    onBlur={saveCdpUrl}
                    onSubmit={saveCdpUrl}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                  <Text class="text-xs text-muted-foreground">{t("settings.developer.browser.cdp_url_hint")}</Text>
                </View>
              </If>
              <View class="gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">{t("settings.developer.browser.executable_label")}</Text>
                <Input
                  testID="developer-browser-executable"
                  value={executable()}
                  placeholder={t("settings.developer.browser.executable_placeholder")}
                  onChange={({ value }) => executable.set(value)}
                  onBlur={saveExecutable}
                  onSubmit={saveExecutable}
                  class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                />
              </View>
            </View>
          </View>
        </View>
      </Scroll>
    </View>
  );
}
