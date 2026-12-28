import { linkedSignal, Scroll, Text, token, View } from "nsh";
import { Button, Select, Switch } from "nsh/base";
import type { TurnFoldMode } from "../../conversation";
import { languagePreference, setLanguagePreference, t } from "../../i18n";
import type { LanguagePreference, MessageKey } from "../../i18n";
import { FONT_SCALE_PRESETS } from "../../theme";
import type { UiContext } from "../../ui-context";
import { POPUP_MOTION_CLASS, popupGlassProps } from "../../ui/glass";
import { switchClasses } from "../../ui/switch";
import {
  setWindowCloseBehavior,
  windowCloseBehavior,
  type WindowCloseBehavior,
} from "../../desktop-lifecycle";
import { Icon } from "../icon";
import { AppUpdateCard } from "../app-update-card";
import { LocalDaemonCard } from "../local-daemon-card";
import { createSettingsAnchors, type SettingsFocusRequest } from "./settings-search";

const LANGUAGE_OPTIONS: { value: LanguagePreference; labelKey: MessageKey }[] = [
  { value: "system", labelKey: "settings.appearance.language.system" },
  { value: "zh-CN", labelKey: "settings.appearance.language.zh_cn" },
  { value: "en", labelKey: "settings.appearance.language.en" },
];

const TURN_FOLD_OPTIONS: { value: TurnFoldMode; labelKey: MessageKey }[] = [
  { value: "compact", labelKey: "settings.appearance.display.turn_fold_compact" },
  { value: "timeline", labelKey: "settings.appearance.display.turn_fold_timeline" },
];

const WINDOW_CLOSE_OPTIONS: { value: WindowCloseBehavior; labelKey: MessageKey }[] = [
  { value: "minimize_to_tray", labelKey: "settings.general.window.close_action_minimize" },
  { value: "quit", labelKey: "settings.general.window.close_action_quit" },
];

function languageLabel(value: LanguagePreference): string {
  const option = LANGUAGE_OPTIONS.find((item) => item.value === value);
  return t(option?.labelKey ?? "settings.appearance.language.system");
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

export function GeneralSettings(props: UiContext & {
  diagnosticsOpenNonce?: number;
  focus?: () => SettingsFocusRequest | null;
}) {
  const { store, themeStore } = props;
  const diagnosticsOpen = linkedSignal(() => (props.diagnosticsOpenNonce ?? 0) > 0);
  const anchors = createSettingsAnchors(() => props.focus?.() ?? null);
  const uiFont = () => themeStore.fonts().ui ?? "";
  const monoFont = () => themeStore.fonts().mono ?? "";
  const showFps = () => store.config()?.developer?.show_fps ?? false;

  const chooseLanguage = (value: LanguagePreference) => {
    setLanguagePreference(value);
    store.saveLanguage(value);
  };
  const chooseUiFont = (family: string | null) => {
    themeStore.setFonts(family ?? "", monoFont());
  };
  const chooseMonoFont = (family: string | null) => {
    themeStore.setFonts(uiFont(), family ?? "");
  };

  return (
    <View testID="general-settings" class="relative min-w-0 flex-1 bg-background">
      <Scroll class="flex-1" fadingEdgeLength={{ start: 10, end: 18 }}>
        <View class="w-full max-w-[960px] gap-6 p-6">
          <View class="gap-2 border-b border-border pb-4">
            <Text class="text-xl font-semibold text-foreground">{t("settings.general.title")}</Text>
            <Text class="text-sm text-muted-foreground">{t("settings.general.description")}</Text>
          </View>

          <View class="gap-3">
            <Text class="text-sm font-semibold text-foreground">{t("settings.appearance.localization.title")}</Text>
            <View class="rounded-xl border border-border">
              <View ref={anchors.bind("language")} class={anchors.rowClass("language", "flex-row items-center gap-4 border-b border-border p-4")}>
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
              <View ref={anchors.bind("ui-font")} class={anchors.rowClass("ui-font", "flex-row items-center gap-4 border-b border-border p-4")}>
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-sm font-medium text-foreground">{t("settings.appearance.fonts.ui")}</Text>
                  <Text class="text-xs text-muted-foreground">{t("settings.appearance.fonts.ui_description")}</Text>
                </View>
                <FontSelect testID="ui-font-select" value={uiFont} fonts={() => themeStore.fontFamilies()} onChange={chooseUiFont} />
              </View>
              <View ref={anchors.bind("mono-font")} class={anchors.rowClass("mono-font", "flex-row items-center gap-4 border-b border-border p-4")}>
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-sm font-medium text-foreground">{t("settings.appearance.fonts.mono")}</Text>
                  <Text class="text-xs text-muted-foreground">{t("settings.appearance.fonts.mono_description")}</Text>
                </View>
                <FontSelect testID="mono-font-select" value={monoFont} fonts={() => themeStore.fontFamilies()} onChange={chooseMonoFont} />
              </View>
              <View ref={anchors.bind("font-scale")} class={anchors.rowClass("font-scale", "flex-row items-center gap-4 p-4")}>
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-sm font-medium text-foreground">{t("settings.appearance.display.font_scale")}</Text>
                  <Text class="text-xs text-muted-foreground">{t("settings.appearance.display.font_scale_description")}</Text>
                </View>
                <View class="flex-row items-center gap-1 rounded-lg border border-border bg-muted/40 p-1">
                  <Each of={FONT_SCALE_PRESETS} key={(preset) => String(preset)}>
                    {(preset) => {
                      const selected = () => Math.abs(themeStore.fontScalePref() - preset()) < 0.01;
                      return (
                        <Button
                          testID={`appearance-font-scale-${Math.round(preset() * 100)}`}
                          selected={selected()}
                          class="rounded-md px-2.5 py-1 text-muted-foreground hover:bg-accent/60 selected:bg-background selected:text-foreground selected:shadow-xs"
                          onPress={() => themeStore.setFontScalePref(preset())}
                        >
                          <Text class="text-xs font-medium">{`${Math.round(preset() * 100)}%`}</Text>
                        </Button>
                      );
                    }}
                  </Each>
                </View>
              </View>
            </View>
          </View>

          <View ref={anchors.bind("turn-fold")} class="gap-3">
            <Text class="text-sm font-semibold text-foreground">{t("settings.general.conversation.title")}</Text>
            <View class={anchors.cardClass("turn-fold")}>
              <View class="flex-row items-center gap-4 p-4">
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-sm font-medium text-foreground">{t("settings.appearance.display.turn_fold")}</Text>
                  <Text class="text-xs text-muted-foreground">{t("settings.appearance.display.turn_fold_description")}</Text>
                </View>
                <View class="flex-row items-center gap-1 rounded-lg border border-border bg-muted/40 p-1">
                  <Each of={TURN_FOLD_OPTIONS} key={(option) => option.value}>
                    {(option) => {
                      const selected = () => themeStore.turnFoldMode() === option().value;
                      return (
                        <Button
                          testID={`appearance-turn-fold-${option().value}`}
                          selected={selected()}
                          class="rounded-md px-2.5 py-1 text-muted-foreground hover:bg-accent/60 selected:bg-background selected:text-foreground selected:shadow-xs"
                          onPress={() => themeStore.setTurnFoldMode(option().value)}
                        >
                          <Text class="text-xs font-medium">{t(option().labelKey)}</Text>
                        </Button>
                      );
                    }}
                  </Each>
                </View>
              </View>
            </View>
          </View>

          <View ref={anchors.bind("close-behavior")} class="gap-3">
            <Text class="text-sm font-semibold text-foreground">{t("settings.general.window.title")}</Text>
            <View class={anchors.cardClass("close-behavior")}>
              <View class="flex-row items-center gap-4 p-4">
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-sm font-medium text-foreground">{t("settings.general.window.close_action_label")}</Text>
                  <Text class="text-xs text-muted-foreground">{t("settings.general.window.close_action_description")}</Text>
                </View>
                <View class="flex-row items-center gap-1 rounded-lg border border-border bg-muted/40 p-1">
                  <Each of={WINDOW_CLOSE_OPTIONS} key={(option) => option.value}>
                    {(option) => {
                      const selected = () => windowCloseBehavior() === option().value;
                      return (
                        <Button
                          testID={`general-close-behavior-${option().value}`}
                          selected={selected()}
                          class="rounded-md px-2.5 py-1 text-muted-foreground hover:bg-accent/60 selected:bg-background selected:text-foreground selected:shadow-xs"
                          onPress={() => setWindowCloseBehavior(option().value)}
                        >
                          <Text class="text-xs font-medium">{t(option().labelKey)}</Text>
                        </Button>
                      );
                    }}
                  </Each>
                </View>
              </View>
            </View>
          </View>

          <View ref={anchors.bind("app-update")} class="gap-3">
            <View class="gap-0.5">
              <Text class="text-sm font-semibold text-foreground">{t("settings.general.updater.title")}</Text>
              <Text class="text-xs text-muted-foreground">{t("settings.general.updater.description")}</Text>
            </View>
            <View class={anchors.cardClass("app-update")}>
              <AppUpdateCard />
            </View>
          </View>

          <View ref={anchors.bind("local-daemon")} class="gap-3">
            <View class="gap-0.5">
              <Text class="text-sm font-semibold text-foreground">{t("settings.general.daemon.title")}</Text>
              <Text class="text-xs text-muted-foreground">{t("settings.general.daemon.description")}</Text>
            </View>
            <View class={anchors.cardClass("local-daemon")}>
              <LocalDaemonCard desktopConn={props.desktopConn} />
            </View>
          </View>

          <View ref={anchors.bind("diagnostics-fps")} testID="appearance-diagnostics" class={anchors.cardClass("diagnostics-fps")}>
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
                  checked={showFps()}
                  accessibilityLabel={t("settings.developer.show_fps.label")}
                  onChange={({ checked }) => store.saveDeveloperOptions({ show_fps: checked })}
                  {...switchClasses("md")}
                />
              </View>
            </If>
          </View>
        </View>
      </Scroll>
    </View>
  );
}
