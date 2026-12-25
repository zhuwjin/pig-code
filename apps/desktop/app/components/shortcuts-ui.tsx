import { effect, keymap, signal, Text, token, View } from "nsh";
import { Button, Dialog, ShortcutInput } from "nsh/base";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE } from "../ui/glass";
import { t, type MessageKey } from "../i18n";
import {
  SHORTCUT_ACTIONS,
  appShortcuts,
  formatShortcutTokens,
  type ShortcutActionDef,
  type ShortcutGroupId,
} from "../shortcuts";
import { Icon } from "./icon";
import { Kbd } from "./kbd";

const GROUPS: readonly { id: ShortcutGroupId; labelKey: MessageKey }[] = [
  { id: "session", labelKey: "shortcuts.group_session" },
  { id: "navigation", labelKey: "shortcuts.group_navigation" },
  { id: "view", labelKey: "shortcuts.group_view" },
];

export function ShortcutBadge(props: { combo: string }) {
  const keys = () => formatShortcutTokens(props.combo);
  return (
    <View class="flex-row items-center gap-1">
      <Each of={keys()} key={(_, index) => String(index)}>
        {(key) => <Kbd>{key()}</Kbd>}
      </Each>
    </View>
  );
}

export function ShortcutsSettingsSection() {
  const feedbackMessage = signal("");

  return (
    <View testID="appearance-shortcuts-section" class="gap-3">
      <View class="flex-row items-start justify-between gap-4">
        <View class="min-w-0 flex-1 gap-1">
          <Text class="text-lg font-semibold text-foreground">{t("shortcuts.title")}</Text>
          <Text class="text-sm text-muted-foreground">{t("shortcuts.description")}</Text>
        </View>
        <If when={appShortcuts.hasAnyCustom()}>
          <Button
            testID="shortcuts-reset-all"
            class="shrink-0 rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-accent"
            onPress={() => {
              feedbackMessage.set("");
              appShortcuts.resetAll();
            }}
          >
            <Text class="text-xs text-foreground">{t("shortcuts.reset_all")}</Text>
          </Button>
        </If>
      </View>

      <If when={Boolean(feedbackMessage())}>
        <View testID="shortcuts-conflict-banner" class="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2">
          <Text class="text-xs text-destructive">{feedbackMessage()}</Text>
        </View>
      </If>

      <View class="gap-3">
        <Each of={GROUPS} key={(group) => group.id}>
          {(group) => {
            const actions = (): ShortcutActionDef[] =>
              SHORTCUT_ACTIONS.filter((def) => def.group === group().id);
            return (
              <View class="rounded-xl border border-border">
                <View class="border-b border-border bg-muted/20 px-4 py-2">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t(group().labelKey)}
                  </Text>
                </View>
                <Each of={actions()} key={(def) => def.id}>
                  {(def) => {
                    const combo = () => appShortcuts.bindingFor(def().id);
                    const customized = () => appShortcuts.isCustomized(def().id);
                    return (
                      <View
                        testID={`shortcut-row-${def().id}`}
                        class="flex-row items-center justify-between gap-3 border-b border-border px-4 py-2.5 last:border-b-0"
                      >
                        <Text class="min-w-0 flex-1 text-sm text-foreground">
                          {t(def().labelKey)}
                        </Text>
                        <View class="flex-row items-center gap-2">
                          <If when={customized()}>
                            <Button
                              testID={`shortcut-reset-${def().id}`}
                              class="rounded-(--radius) px-2 py-1 hover:bg-accent"
                              onPress={() => {
                                feedbackMessage.set("");
                                appShortcuts.resetBinding(def().id);
                              }}
                            >
                              <Text class="text-[11px] text-muted-foreground">
                                {t("shortcuts.reset_one")}
                              </Text>
                            </Button>
                          </If>
                          <ShortcutInput
                            testID={`shortcut-input-${def().id}`}
                            value={combo()}
                            placeholder={t("shortcuts.recording")}
                            accessibilityLabel={t(def().labelKey)}
                            onFocus={() => {
                              feedbackMessage.set("");
                              appShortcuts.recording.set(def().id);
                            }}
                            onBlur={() => {
                              if (appShortcuts.recording() === def().id) {
                                appShortcuts.recording.set(null);
                              }
                            }}
                            onChange={({ value }) => {
                              const trimmed = value.trim();
                              if (!trimmed) {
                                feedbackMessage.set("");
                                appShortcuts.resetBinding(def().id);
                                return;
                              }
                              const outcome = appShortcuts.setBinding(def().id, trimmed);
                              if (!outcome.ok) {
                                feedbackMessage.set(
                                  outcome.reason === "conflict"
                                    ? t("shortcuts.conflict", { name: t(outcome.conflict.labelKey) })
                                    : t("shortcuts.modifier_required"),
                                );
                                return;
                              }
                              feedbackMessage.set("");
                            }}
                            class="min-w-[88px] items-center justify-center rounded-(--radius) border border-border/80 bg-card px-2.5 py-1 font-mono text-xs font-medium text-foreground hover:bg-accent focus:border-primary focus:bg-primary/15 focus:text-primary"
                          />
                        </View>
                      </View>
                    );
                  }}
                </Each>
              </View>
            );
          }}
        </Each>
      </View>
    </View>
  );
}

export function ShortcutsCheatSheetDialog(props: {
  onClose: () => void;
  onOpenSettings: () => void;
}) {
  effect(() => keymap.bind({ escape: props.onClose }, { when: "always", overFocused: true }));

  return (
    <Dialog
      open
      animation="fade"
      backdropClass="bg-popover/80"
      backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      testID="shortcuts-cheatsheet-dialog"
      class="mx-auto mt-[96px] w-[540px] max-w-[92%] overflow-hidden rounded-xl border border-border bg-popover/95 shadow-xl"
      style={FLOATING_GLASS_STYLE}
    >
      <View class="flex-row items-center justify-between border-b border-border px-4 py-3">
        <View class="flex-row items-center gap-2">
          <Icon name="keyboard" size={16} color={token("primary")} />
          <Text class="text-sm font-semibold text-foreground">
            {t("shortcuts.cheatsheet_title")}
          </Text>
        </View>
        <View class="flex-row items-center gap-2">
          <Button
            testID="shortcuts-cheatsheet-customize"
            class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent"
            onPress={() => {
              props.onClose();
              props.onOpenSettings();
            }}
          >
            <Text class="text-xs text-foreground">{t("shortcuts.open_settings")}</Text>
          </Button>
          <Button
            testID="shortcuts-cheatsheet-close"
            accessibilityLabel={t("common.close")}
            class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-accent"
            onPress={props.onClose}
          >
            <Icon name="x" size={14} color={token("muted-foreground")} />
          </Button>
        </View>
      </View>
      <View class="gap-3 p-4">
        <Each of={GROUPS} key={(group) => group.id}>
          {(group) => {
            const actions = (): ShortcutActionDef[] =>
              SHORTCUT_ACTIONS.filter((def) => def.group === group().id);
            return (
              <View class="gap-1.5">
                <Text class="text-[11px] font-medium text-muted-foreground">
                  {t(group().labelKey)}
                </Text>
                <View class="rounded-lg border border-border/70 bg-background/50">
                  <Each of={actions()} key={(def) => def.id}>
                    {(def) => (
                      <View class="flex-row items-center justify-between gap-3 border-b border-border/60 px-3 py-2 last:border-b-0">
                        <Text class="text-xs text-foreground">{t(def().labelKey)}</Text>
                        <ShortcutBadge combo={appShortcuts.bindingFor(def().id)} />
                      </View>
                    )}
                  </Each>
                </View>
              </View>
            );
          }}
        </Each>
        <Text class="text-[11px] text-muted-foreground">{t("shortcuts.cheatsheet_hint")}</Text>
      </View>
    </Dialog>
  );
}
