import { linkedSignal, Scroll, Text, View } from "nsh";
import { Input, Switch } from "nsh/base";
import { t } from "../../i18n";
import type { BrowserMode } from "../../protocol";
import type { UiContext } from "../../ui-context";
import { switchClasses } from "../../ui/switch";
import { Segmented } from "../segmented";
import { createSettingsAnchors, type SettingsFocusRequest } from "./settings-search";

function parseAppList(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[,;\n]+/)) {
    const cleaned = part.trim();
    const key = cleaned.toLowerCase();
    if (!cleaned || seen.has(key)) continue;
    seen.add(key);
    out.push(cleaned);
  }
  return out;
}

export function ToolsSettings(props: UiContext & {
  focus?: () => SettingsFocusRequest | null;
}) {
  const anchors = createSettingsAnchors(() => props.focus?.() ?? null);
  const config = () => props.store.config();
  const browserMode = (): BrowserMode => config()?.browser?.mode ?? "headless";
  const cdpUrl = linkedSignal(() => config()?.browser?.cdp_url ?? "");
  const executable = linkedSignal(() => config()?.browser?.executable ?? "");
  const desktopEnabled = () => config()?.desktop?.enabled ?? false;
  const desktopDeniedInput = linkedSignal(() => (config()?.desktop?.denied_apps ?? []).join(", "));
  const desktopAllowedInput = linkedSignal(() => (config()?.desktop?.allowed_apps ?? []).join(", "));

  const codeMode = () => config()?.code_mode ?? "off";

  const codeModeOptions = () => [
    { value: "off" as const, label: t("settings.developer.code_mode.mode_off") },
    { value: "hybrid" as const, label: t("settings.developer.code_mode.mode_hybrid") },
    { value: "code_only" as const, label: t("settings.developer.code_mode.mode_code_only") },
  ];

  const codeModeHintKey = () => {
    const mode = codeMode();
    if (mode === "hybrid") return "settings.developer.code_mode.hint_hybrid" as const;
    if (mode === "code_only") return "settings.developer.code_mode.hint_code_only" as const;
    return "settings.developer.code_mode.hint_off" as const;
  };

  const browserModeOptions = () => [
    { value: "headless" as const, label: t("settings.developer.browser.mode_headless") },
    { value: "attach" as const, label: t("settings.developer.browser.mode_attach") },
    { value: "headed" as const, label: t("settings.developer.browser.mode_headed") },
  ];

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

  const saveDesktopDeniedApps = () => {
    const next = parseAppList(desktopDeniedInput());
    const saved = config()?.desktop?.denied_apps ?? [];
    if (next.length !== saved.length || next.some((item, index) => item !== saved[index])) {
      props.store.saveDesktopOptions({ denied_apps: next });
    }
  };

  const saveDesktopAllowedApps = () => {
    const next = parseAppList(desktopAllowedInput());
    const saved = config()?.desktop?.allowed_apps ?? [];
    if (next.length !== saved.length || next.some((item, index) => item !== saved[index])) {
      props.store.saveDesktopOptions({ allowed_apps: next });
    }
  };

  return (
    <View testID="tools-settings" class="relative min-w-0 flex-1 bg-background">
      <Scroll class="flex-1" fadingEdgeLength={{ start: 10, end: 18 }}>
        <View class="w-full max-w-[960px] gap-6 p-6">
          <View class="gap-2 border-b border-border pb-4">
            <Text class="text-xl font-semibold text-foreground">{t("settings.tools.title")}</Text>
            <Text class="text-sm text-muted-foreground">{t("settings.tools.description")}</Text>
          </View>

          <View ref={anchors.bind("code-mode")} testID="developer-code-mode-section" class={anchors.cardClass("code-mode")}>
            <View class="gap-1 border-b border-border p-4">
              <Text class="text-sm font-medium text-foreground">{t("settings.developer.code_mode.title")}</Text>
              <Text class="text-xs text-muted-foreground">{t("settings.developer.code_mode.description")}</Text>
            </View>
            <View class="gap-3 p-4">
              <View class="flex-row items-center justify-between gap-4">
                <Text class="text-sm font-medium text-foreground">{t("settings.developer.code_mode.mode_label")}</Text>
                <Segmented
                  testID="developer-code-mode"
                  options={codeModeOptions()}
                  value={codeMode()}
                  onChange={(mode) => props.store.saveCodeMode(mode)}
                />
              </View>
              <Text testID="developer-code-mode-hint" class="text-xs leading-5 text-muted-foreground">
                {t(codeModeHintKey())}
              </Text>
            </View>
          </View>

          <View ref={anchors.bind("browser-automation")} testID="developer-browser-section" class={anchors.cardClass("browser-automation")}>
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
                    autoCorrect={false}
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
                  autoCorrect={false}
                  onChange={({ value }) => executable.set(value)}
                  onBlur={saveExecutable}
                  onSubmit={saveExecutable}
                  class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                />
              </View>
            </View>
          </View>

          <View ref={anchors.bind("desktop-control")} testID="developer-desktop-section" class={anchors.cardClass("desktop-control")}>
            <View class="flex-row items-center gap-4 border-b border-border p-4">
              <View class="min-w-0 flex-1 gap-1">
                <Text class="text-sm font-medium text-foreground">{t("settings.developer.desktop.title")}</Text>
                <Text class="text-xs text-muted-foreground">{t("settings.developer.desktop.description")}</Text>
              </View>
              <Switch
                testID="developer-desktop-enabled"
                checked={desktopEnabled()}
                disabled={!config()}
                accessibilityLabel={t("settings.developer.desktop.title")}
                onChange={({ checked }) => props.store.saveDesktopOptions({ enabled: checked })}
                {...switchClasses("md")}
              />
            </View>
            <If when={desktopEnabled()}>
              <View class="gap-4 p-4">
                <View class="gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.developer.desktop.denied_apps_label")}</Text>
                  <Input
                    testID="developer-desktop-denied-apps"
                    value={desktopDeniedInput()}
                    placeholder={t("settings.developer.desktop.denied_apps_placeholder")}
                    onChange={({ value }) => desktopDeniedInput.set(value)}
                    onBlur={saveDesktopDeniedApps}
                    onSubmit={saveDesktopDeniedApps}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                  <Text class="text-xs text-muted-foreground">{t("settings.developer.desktop.denied_apps_hint")}</Text>
                </View>
                <View class="gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.developer.desktop.allowed_apps_label")}</Text>
                  <Input
                    testID="developer-desktop-allowed-apps"
                    value={desktopAllowedInput()}
                    placeholder={t("settings.developer.desktop.allowed_apps_placeholder")}
                    onChange={({ value }) => desktopAllowedInput.set(value)}
                    onBlur={saveDesktopAllowedApps}
                    onSubmit={saveDesktopAllowedApps}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                  <Text class="text-xs text-muted-foreground">{t("settings.developer.desktop.allowed_apps_hint")}</Text>
                </View>
              </View>
            </If>
          </View>
        </View>
      </Scroll>
    </View>
  );
}
